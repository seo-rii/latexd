use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{Display, Formatter},
    fs,
    process::Output,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use anyhow::Context;
use camino::{Utf8Path, Utf8PathBuf};
use hmr_protocol::{Diagnostic, DiagnosticLevel, PageAnchors, PagePatchOp, PagePreviewArtifact};
use tex_aux::{
    MaterializedProject, MaterializedRewriteSpan, PageSourceSlice, SemanticAux, SourceSpan,
    derive_semantic_aux, derive_semantic_aux_index, materialize_project_for_vm,
    parse_concrete_semantic_aux, scan_project,
    serialize_concrete_semantic_aux_backdated_with_previous,
    serialize_semantic_aux_backdated_with_previous,
};
use tex_bootstrap::{
    ProjectPageMeta, ProjectPdfBuild, ProjectReplayCheckpoint, ProjectRunResult,
    build_project_pdf_from_checkpoint, build_project_pdf_from_checkpoint_with_mounts,
    capture_page_checkpoints_with_mounts, compile_mini_kernel_snapshot,
    run_project_pdf_from_base_snapshot, run_project_pdf_from_base_snapshot_with_mounts,
};
use tex_checkpoint::{
    CheckpointAttachmentCounts, CheckpointBundle, CheckpointBundleReuse, CheckpointKind,
    CheckpointPage, CheckpointSuppressionCounts, CheckpointWriteOutcome, InputBoundaryCheckpoint,
    SNAPSHOT_WRITE_POLICY, ShipoutCheckpoint, SnapshotWritePolicyObservation, StoredCheckpoint,
    build_checkpoint_bundle_with_shipouts_and_stats, checkpoint_is_replay_safe,
    find_unchanged_tail, load_checkpoint_bundle_for_reuse, preamble_key_for_source,
    save_checkpoint_bundle_with_stats, select_reusable_preamble,
};
use tex_pdf::{
    render_display_list_pdf_with_materialized_assets_and_tex_fonts,
    render_display_list_svg_with_materialized_assets,
};
use tex_render_assets::{
    pdf_page_count, prepare_pdf_form, prepare_svg_materialization, svg_embedded_asset_refs,
};
use tex_render_model::{
    AuxView, DocumentIr, DrawOp, GraphicAssetDimensions, GraphicAssetFormat, GraphicAssetRequest,
    GraphicPageSelection, MaterializedGraphicAsset, PageDisplayList, PreparedPdfForm,
    ProvenanceSpan, RenderEvent, RenderEventEnvelope, RenderEventStream, to_pretty_json,
};
use tex_tokens::ControlSequenceInterner;
use tex_vm::{VmDiagnostic, VmDiagnosticKind, VmModuleCheckpointKind, VmReplayFrame};
use tex_world::{CompilerMode, ProjectManifest, normalize_relative_path, read_tex_source_lossy};

use crate::{
    engine_backend::{self, EngineBackend},
    prepared_asset_cache::PreparedAssetCache,
    viewer_prefixed_path,
};

#[derive(Debug, Clone)]
pub struct CompilerDriver {
    compiler_bin: Option<String>,
    compiler_args: Vec<String>,
    preview_artifacts: bool,
    pub(super) tile_paint: Option<crate::renderer_paint::TilePaintCache>,
}

/// Owned by a single serialized daemon build loop. A computed revision
/// becomes eligible only if the daemon subsequently published that revision.
#[derive(Default)]
pub(crate) struct PreviewSession {
    revision: u64,
    resolver: [u8; 32],
    project: tex_bootstrap::ProjectSession,
    engine: Option<EngineBackend>,
    /// Ends a run of the engine that has become useless.
    pub(crate) stop: Arc<AtomicBool>,
}

const EXTERNAL_COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug)]
enum ExternalCommandError {
    Spawn(std::io::Error),
    Timeout,
}

#[derive(Debug, Clone)]
pub struct CompileRequest {
    pub root: Utf8PathBuf,
    pub manifest: ProjectManifest,
    pub toplevel: Utf8PathBuf,
    pub rev: u64,
    pub build_root: Utf8PathBuf,
    pub changed_files: Vec<Utf8PathBuf>,
}

#[derive(Debug, Clone)]
pub struct CompileOutcome {
    pub pdf_path: Utf8PathBuf,
    pub diagnostics: Vec<Diagnostic>,
    pub dep_trace: DepTrace,
    /// VM execution pages used by checkpoint and replay compatibility.
    pub page_metadata: Vec<PageArtifactMeta>,
    /// Authoritative presentation pages derived from `PageDisplayList`.
    pub renderer_page_metadata: Vec<PageArtifactMeta>,
    pub page_artifacts: Vec<PagePreviewArtifact>,
    pub page_anchors: BTreeMap<String, PageAnchors>,
    pub reused_checkpoint_id: Option<String>,
    pub unchanged_tail: Option<UnchangedTail>,
    pub page_patches: Vec<PagePatchOp>,
}

#[derive(Debug, Clone)]
pub struct CompileFailure {
    pub diagnostics: Vec<Diagnostic>,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct InternalRenderIrCapture {
    pub legacy_output: String,
    pub events: RenderEventStream,
    pub document_ir: DocumentIr,
    pub page_display_lists: Vec<PageDisplayList>,
    pub display_list_pdf: Vec<u8>,
    pub source_files: BTreeMap<Utf8PathBuf, String>,
    pub materialized_assets: BTreeMap<GraphicAssetRequest, MaterializedGraphicAsset>,
    pub prepared_asset_cache_stats: PreparedAssetCacheStats,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PreparedAssetCacheStats {
    pub hits: usize,
    pub misses: usize,
    pub writes: usize,
    pub read_errors: usize,
    pub write_errors: usize,
}

#[derive(Debug, Clone)]
enum ResolvedGraphicAssetMaterializer {
    Source,
    Svg,
    External {
        ghostscript: Option<ResolvedGraphicConverter>,
        pdftoppm: Option<ResolvedGraphicConverter>,
    },
}

#[derive(Debug, Clone)]
struct ResolvedGraphicConverter {
    program: std::path::PathBuf,
}

impl ResolvedGraphicAssetMaterializer {
    fn persistent_cache_identity(&self) -> Option<&str> {
        match self {
            Self::Source => Some("source"),
            Self::Svg => Some("svg"),
            Self::External { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalRenderArtifactPaths {
    pub legacy_output: Utf8PathBuf,
    pub events: Utf8PathBuf,
    pub document_ir: Utf8PathBuf,
    pub page_display_list: Utf8PathBuf,
    pub prepared_asset_cache: Utf8PathBuf,
    pub display_list_svgs: Vec<Utf8PathBuf>,
    pub display_list_pdf: Utf8PathBuf,
    pub fallback_sources: Vec<Utf8PathBuf>,
}

pub(crate) fn render_ir_display_list_svg_file_name(page_id: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    let mut escaped_page_id = String::with_capacity(page_id.len());
    for byte in page_id.bytes() {
        match byte {
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'-' | b'_' => {
                escaped_page_id.push(byte as char);
            }
            _ => {
                escaped_page_id.push('_');
                escaped_page_id.push(HEX[(byte >> 4) as usize] as char);
                escaped_page_id.push(HEX[(byte & 0x0f) as usize] as char);
            }
        }
    }

    format!("display-list-page-{escaped_page_id}.svg")
}

impl InternalRenderIrCapture {
    pub fn write_debug_artifacts(
        &self,
        output_dir: impl AsRef<Utf8Path>,
    ) -> anyhow::Result<InternalRenderArtifactPaths> {
        let output_dir = output_dir.as_ref();
        fs::create_dir_all(output_dir.as_std_path())
            .with_context(|| format!("failed to create render artifact dir {output_dir}"))?;

        let fallback_sources = self
            .events
            .events
            .iter()
            .filter_map(|envelope| match &envelope.event {
                RenderEvent::RawFallback(fallback) => fallback.full_source_artifact.as_deref(),
                _ => None,
            })
            .map(|relative_path| output_dir.join(relative_path))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();

        let paths = InternalRenderArtifactPaths {
            legacy_output: output_dir.join("legacy-output.txt"),
            events: output_dir.join("events.json"),
            document_ir: output_dir.join("document-ir.json"),
            page_display_list: output_dir.join("page-display-list.json"),
            prepared_asset_cache: output_dir.join("prepared-asset-cache.json"),
            display_list_svgs: self
                .page_display_lists
                .iter()
                .map(|page| output_dir.join(render_ir_display_list_svg_file_name(&page.page_id)))
                .collect(),
            display_list_pdf: output_dir.join("display-list.pdf"),
            fallback_sources,
        };

        fs::write(paths.legacy_output.as_std_path(), &self.legacy_output)
            .with_context(|| format!("failed to write {}", paths.legacy_output))?;
        fs::write(
            paths.events.as_std_path(),
            to_pretty_json(&self.events).context("failed to serialize render events artifact")?,
        )
        .with_context(|| format!("failed to write {}", paths.events))?;
        fs::write(
            paths.document_ir.as_std_path(),
            to_pretty_json(&self.document_ir)
                .context("failed to serialize document IR artifact")?,
        )
        .with_context(|| format!("failed to write {}", paths.document_ir))?;
        fs::write(
            paths.page_display_list.as_std_path(),
            to_pretty_json(&self.page_display_lists)
                .context("failed to serialize page display-list artifact")?,
        )
        .with_context(|| format!("failed to write {}", paths.page_display_list))?;
        fs::write(
            paths.prepared_asset_cache.as_std_path(),
            to_pretty_json(&self.prepared_asset_cache_stats)
                .context("failed to serialize prepared asset cache stats artifact")?,
        )
        .with_context(|| format!("failed to write {}", paths.prepared_asset_cache))?;
        for (page, path) in self.page_display_lists.iter().zip(&paths.display_list_svgs) {
            let svg = render_display_list_svg_with_materialized_assets(page, |request| {
                self.materialized_assets.get(request).cloned()
            });
            fs::write(path.as_std_path(), svg)
                .with_context(|| format!("failed to write {path}"))?;
        }
        fs::write(paths.display_list_pdf.as_std_path(), &self.display_list_pdf)
            .with_context(|| format!("failed to write {}", paths.display_list_pdf))?;

        for envelope in &self.events.events {
            let RenderEvent::RawFallback(fallback) = &envelope.event else {
                continue;
            };
            let Some(relative_path) = &fallback.full_source_artifact else {
                continue;
            };
            let ProvenanceSpan::File(span) = &envelope.meta.source.primary else {
                continue;
            };
            let Some(source) = self.source_files.get(&span.path) else {
                continue;
            };
            let start = span.start_utf8 as usize;
            let end = span.end_utf8 as usize;
            if start > end
                || end > source.len()
                || !source.is_char_boundary(start)
                || !source.is_char_boundary(end)
            {
                continue;
            }
            let artifact_path = output_dir.join(relative_path);
            if let Some(parent) = artifact_path.parent() {
                fs::create_dir_all(parent.as_std_path())
                    .with_context(|| format!("failed to create fallback artifact dir {parent}"))?;
            }
            fs::write(artifact_path.as_std_path(), &source[start..end])
                .with_context(|| format!("failed to write {artifact_path}"))?;
        }

        Ok(paths)
    }
}

pub fn capture_internal_render_ir(
    source_path: impl Into<Utf8PathBuf>,
    source: &str,
    aux: &impl AuxView,
) -> InternalRenderIrCapture {
    capture_internal_render_ir_with_options(source_path.into(), source, aux, &[], None, None)
}

pub fn capture_internal_render_ir_with_mounted_files(
    source_path: impl Into<Utf8PathBuf>,
    source: &str,
    aux: &impl AuxView,
    mounted_files: &[(&str, &str)],
) -> InternalRenderIrCapture {
    capture_internal_render_ir_with_options(
        source_path.into(),
        source,
        aux,
        mounted_files,
        None,
        None,
    )
}

pub fn capture_internal_render_ir_from_project_root(
    root: impl AsRef<Utf8Path>,
    source_path: impl Into<Utf8PathBuf>,
    aux: &impl AuxView,
) -> anyhow::Result<InternalRenderIrCapture> {
    let root = root.as_ref();
    let source_path = source_path.into();
    let source = read_render_ir_source(root, &source_path)?;
    Ok(capture_internal_render_ir_with_options(
        source_path,
        &source,
        aux,
        &[],
        Some(root),
        None,
    ))
}

pub fn capture_internal_render_ir_from_project_root_with_asset_cache(
    root: impl AsRef<Utf8Path>,
    source_path: impl Into<Utf8PathBuf>,
    aux: &impl AuxView,
    prepared_asset_cache_root: impl AsRef<Utf8Path>,
) -> anyhow::Result<InternalRenderIrCapture> {
    let root = root.as_ref();
    let source_path = source_path.into();
    let source = read_render_ir_source(root, &source_path)?;
    Ok(capture_internal_render_ir_with_options(
        source_path,
        &source,
        aux,
        &[],
        Some(root),
        Some(prepared_asset_cache_root.as_ref()),
    ))
}

fn read_render_ir_source(root: &Utf8Path, source_path: &Utf8Path) -> anyhow::Result<String> {
    read_tex_source_lossy(&root.join(source_path))
        .with_context(|| format!("failed to read render IR source {}", root.join(source_path)))
}

fn capture_internal_render_ir_with_options(
    source_path: Utf8PathBuf,
    source: &str,
    aux: &impl AuxView,
    mounted_files: &[(&str, &str)],
    file_root: Option<&Utf8Path>,
    prepared_asset_cache_root: Option<&Utf8Path>,
) -> InternalRenderIrCapture {
    let mut interner = ControlSequenceInterner::new();
    let mut vm = tex_vm::Vm::new(&mut interner);
    vm.set_entry_source_path(source_path.clone());
    if let Some(root) = file_root {
        vm.set_file_root(root.to_path_buf());
    }
    for (path, source) in mounted_files {
        vm.mount_file(*path, *source);
    }
    vm.enable_render_event_capture();
    vm.enable_structured_table_events();
    let outcome = vm.run_plain(source);
    let mut source_files = BTreeMap::new();
    source_files.insert(source_path.clone(), source.to_string());
    for (path, source) in mounted_files {
        source_files.insert(Utf8PathBuf::from(*path), (*source).to_string());
    }
    lower_internal_render_events_with_options(
        source_path,
        outcome.output,
        outcome.render_events,
        source_files,
        aux,
        file_root,
        prepared_asset_cache_root,
        true,
    )
}

fn capture_internal_render_ir_from_project_run_with_asset_cache(
    root: impl AsRef<Utf8Path>,
    run: &ProjectRunResult,
    aux: &impl AuxView,
    rewrite_spans: &BTreeMap<Utf8PathBuf, Vec<MaterializedRewriteSpan>>,
    prepared_asset_cache_root: impl AsRef<Utf8Path>,
    export_full_pdf: bool,
) -> anyhow::Result<InternalRenderIrCapture> {
    let root = root.as_ref();
    let mut source_files = BTreeMap::new();
    source_files.insert(
        run.toplevel.clone(),
        read_render_ir_source(root, &run.toplevel)?,
    );
    for path in &run.loaded_modules {
        if source_files.contains_key(path) {
            continue;
        }
        if let Ok(source) = read_render_ir_source(root, path) {
            source_files.insert(path.clone(), source);
        }
    }
    let mut render_events = run.render_events.clone();
    remap_render_event_provenance(&mut render_events, rewrite_spans);
    Ok(lower_internal_render_events_with_options(
        run.toplevel.clone(),
        run.output.clone(),
        render_events,
        source_files,
        aux,
        Some(root),
        Some(prepared_asset_cache_root.as_ref()),
        export_full_pdf,
    ))
}

fn derive_aux_from_display_pages(
    scan: &tex_aux::ProjectScan,
    pages: &[PageDisplayList],
) -> SemanticAux {
    let slices = pages
        .iter()
        .enumerate()
        .map(|(index, page)| PageSourceSlice {
            page_index: index,
            source_spans: page
                .source_spans
                .iter()
                .map(|span| SourceSpan {
                    file: span.path.clone(),
                    start_utf8: span.start_utf8,
                    end_utf8: span.end_utf8,
                })
                .collect(),
        })
        .collect::<Vec<_>>();
    let mut aux = derive_semantic_aux(scan, &slices);
    // Explicit emitted destinations override source-range heuristics, including
    // labels just before a page break whose following content ships later.
    for (index, page) in pages.iter().enumerate() {
        for op in &page.ops {
            if let DrawOp::NamedDestination(destination) = op {
                for label in &mut aux.labels {
                    if label.key == destination.name {
                        label.page = index as u32 + 1;
                    }
                }
            }
        }
    }
    aux
}

fn remap_render_event_provenance(
    events: &mut [RenderEventEnvelope],
    rewrite_spans: &BTreeMap<Utf8PathBuf, Vec<MaterializedRewriteSpan>>,
) {
    for event in events {
        remap_source_provenance(&mut event.meta.source, rewrite_spans);
        if let RenderEvent::Table(table) = &mut event.event {
            for row in &mut table.rows {
                if let Some(source) = &mut row.source {
                    remap_source_provenance(source, rewrite_spans);
                }
                for cell in &mut row.cells {
                    if let Some(source) = &mut cell.source {
                        remap_source_provenance(source, rewrite_spans);
                    }
                }
            }
        }
    }
}

fn remap_source_provenance(
    source: &mut tex_render_model::SourceProvenance,
    rewrite_spans: &BTreeMap<Utf8PathBuf, Vec<MaterializedRewriteSpan>>,
) {
    remap_provenance_span(&mut source.primary, rewrite_spans);
    for related in &mut source.related {
        remap_provenance_span(&mut related.span, rewrite_spans);
    }
    for frame in &mut source.expansion_stack {
        remap_provenance_span(&mut frame.call_span, rewrite_spans);
        if let Some(definition_span) = &mut frame.definition_span {
            remap_provenance_span(definition_span, rewrite_spans);
        }
    }
}

fn remap_provenance_span(
    span: &mut ProvenanceSpan,
    rewrite_spans: &BTreeMap<Utf8PathBuf, Vec<MaterializedRewriteSpan>>,
) {
    let ProvenanceSpan::File(span) = span else {
        return;
    };
    let Some(rewrites) = rewrite_spans.get(&span.path) else {
        return;
    };
    let start_utf8 = source_offset_from_materialized(span.start_utf8, rewrites, false);
    let end_utf8 = source_offset_from_materialized(span.end_utf8, rewrites, true);
    span.start_utf8 = start_utf8;
    span.end_utf8 = end_utf8.max(start_utf8);
}

fn source_offset_from_materialized(
    output_offset_utf8: u32,
    rewrite_spans: &[MaterializedRewriteSpan],
    round_up: bool,
) -> u32 {
    let mut source_cursor = 0u32;
    let mut output_cursor = 0u32;
    for rewrite in rewrite_spans {
        if output_offset_utf8 < rewrite.output_start_utf8 {
            return source_cursor.saturating_add(output_offset_utf8.saturating_sub(output_cursor));
        }
        let output_len = rewrite
            .output_end_utf8
            .saturating_sub(rewrite.output_start_utf8);
        let source_len = rewrite.end_utf8.saturating_sub(rewrite.start_utf8);
        if output_len > 0 && output_offset_utf8 <= rewrite.output_end_utf8 {
            let relative = output_offset_utf8.saturating_sub(rewrite.output_start_utf8) as u64;
            let numerator = relative.saturating_mul(source_len as u64);
            let output_len = output_len as u64;
            let mapped = if round_up {
                numerator.saturating_add(output_len - 1) / output_len
            } else {
                numerator / output_len
            };
            return rewrite
                .start_utf8
                .saturating_add(u32::try_from(mapped).unwrap_or(u32::MAX));
        }
        source_cursor = rewrite.end_utf8;
        output_cursor = rewrite.output_end_utf8;
    }
    source_cursor.saturating_add(output_offset_utf8.saturating_sub(output_cursor))
}

fn lower_internal_render_events_with_options(
    source_path: Utf8PathBuf,
    legacy_output: String,
    render_events: Vec<RenderEventEnvelope>,
    source_files: BTreeMap<Utf8PathBuf, String>,
    aux: &impl AuxView,
    file_root: Option<&Utf8Path>,
    prepared_asset_cache_root: Option<&Utf8Path>,
    export_full_pdf: bool,
) -> InternalRenderIrCapture {
    let mut events = RenderEventStream::new(Some(source_path.to_string()), render_events);
    let mut prepared_pdf_forms = BTreeMap::<GraphicAssetRequest, PreparedPdfForm>::new();
    let mut prepared_pdf_source_bytes = BTreeMap::<GraphicAssetRequest, Vec<u8>>::new();
    if let Some(root) = file_root {
        expand_included_pdf_events(&mut events, root);
        for envelope in &mut events.events {
            let graphic = match &mut envelope.event {
                RenderEvent::GraphicRef(graphic) | RenderEvent::IncludePdf(graphic) => graphic,
                _ => continue,
            };
            if graphic.asset_format.is_some()
                && graphic.asset_format != Some(GraphicAssetFormat::Pdf)
            {
                continue;
            }
            let Some(bytes) = read_graphic_asset(root, &graphic.path) else {
                continue;
            };
            if graphic.asset_format != Some(GraphicAssetFormat::Pdf)
                && GraphicAssetFormat::from_bytes(&bytes) != Some(GraphicAssetFormat::Pdf)
            {
                continue;
            }
            graphic.asset_format = Some(GraphicAssetFormat::Pdf);
            graphic.asset_hash = Some(format!("blake3:{}", blake3::hash(&bytes).to_hex()));
            let request = GraphicAssetRequest {
                asset_ref: graphic.path.clone(),
                source_format: graphic.asset_format,
                page_selection: graphic.page_selection.clone(),
                asset_hash: graphic.asset_hash.clone(),
            };
            if !prepared_pdf_forms.contains_key(&request)
                && let Ok(form) = prepare_pdf_form(&request, &bytes)
            {
                prepared_pdf_forms.insert(request.clone(), form);
            }
            prepared_pdf_source_bytes.insert(request.clone(), bytes);
            if let Some(form) = prepared_pdf_forms.get(&request) {
                graphic.asset_dimensions = Some(GraphicAssetDimensions {
                    width_px: form.natural_width_pt.round().max(1.0) as u32,
                    height_px: form.natural_height_pt.round().max(1.0) as u32,
                    density: None,
                    natural_width_pt_milli: Some(
                        (form.natural_width_pt * 1000.0).round().max(1.0) as u32
                    ),
                    natural_height_pt_milli: Some(
                        (form.natural_height_pt * 1000.0).round().max(1.0) as u32,
                    ),
                });
            }
        }
    }
    let document_ir = tex_layout::build_document_ir(&events, aux);
    let display_list_options = tex_layout::PageDisplayListOptions::for_document_ir(&document_ir);
    let mut page_display_lists =
        tex_layout::build_page_display_lists(&document_ir, display_list_options);
    annotate_display_list_image_diagnostics(&events, &mut page_display_lists);
    let mut materialized_assets = BTreeMap::new();
    let mut prepared_asset_cache_stats = PreparedAssetCacheStats::default();
    let prepared_asset_cache = prepared_asset_cache_root
        .map(|cache_root| PreparedAssetCache::new(cache_root.to_path_buf()));
    let mut resolved_materializers = BTreeMap::new();
    if let Some(root) = file_root {
        let asset_requests = page_display_lists
            .iter()
            .flat_map(|page| &page.ops)
            .filter_map(|op| match op {
                DrawOp::Image(image) => Some(GraphicAssetRequest::from(image)),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        for request in asset_requests {
            let Some(source_bytes) = prepared_pdf_source_bytes
                .remove(&request)
                .or_else(|| read_graphic_asset(root, &request.asset_ref))
            else {
                continue;
            };
            let detected_format = GraphicAssetFormat::from_bytes(&source_bytes);
            let materializer = resolved_materializers
                .entry((request.source_format, detected_format))
                .or_insert_with(|| resolve_graphic_asset_materializer(&request, detected_format))
                .clone();
            let embedded_assets = if matches!(&materializer, ResolvedGraphicAssetMaterializer::Svg)
            {
                std::str::from_utf8(&source_bytes)
                    .ok()
                    .map(|svg_text| {
                        svg_embedded_asset_refs(svg_text, &request.asset_ref)
                            .into_iter()
                            .map(|asset_ref| {
                                let bytes = read_graphic_asset(root, &asset_ref);
                                (asset_ref, bytes)
                            })
                            .collect::<BTreeMap<_, _>>()
                    })
                    .unwrap_or_default()
            } else {
                BTreeMap::new()
            };
            let lookup_hash = materializer.persistent_cache_identity().map(|identity| {
                PreparedAssetCache::lookup_hash(&request, &source_bytes, &embedded_assets, identity)
            });
            if let (Some(cache), Some(lookup_hash)) = (&prepared_asset_cache, &lookup_hash) {
                match cache.load(&lookup_hash, &request) {
                    Ok(Some(materialized)) => {
                        prepared_asset_cache_stats.hits += 1;
                        materialized_assets.insert(request, materialized);
                        continue;
                    }
                    Ok(None) => prepared_asset_cache_stats.misses += 1,
                    Err(_) => {
                        prepared_asset_cache_stats.misses += 1;
                        prepared_asset_cache_stats.read_errors += 1;
                    }
                }
            }
            let Some((materialized, cacheable)) = materialize_display_list_asset(
                &request,
                source_bytes,
                &embedded_assets,
                prepared_pdf_forms.remove(&request),
                &materializer,
            ) else {
                continue;
            };
            if cacheable
                && let (Some(cache), Some(lookup_hash)) = (&prepared_asset_cache, &lookup_hash)
            {
                match cache.store(&lookup_hash, &request, &materialized) {
                    Ok(()) => prepared_asset_cache_stats.writes += 1,
                    Err(_) => prepared_asset_cache_stats.write_errors += 1,
                }
            }
            materialized_assets.insert(request, materialized);
        }
    }
    let display_list_pdf = if export_full_pdf {
        render_display_list_pdf_with_materialized_assets_and_tex_fonts(
            &page_display_lists,
            |request| materialized_assets.get(request).cloned(),
        )
    } else {
        Vec::new()
    };
    InternalRenderIrCapture {
        legacy_output,
        events,
        document_ir,
        page_display_lists,
        display_list_pdf,
        source_files,
        materialized_assets,
        prepared_asset_cache_stats,
    }
}

fn annotate_display_list_image_diagnostics(
    events: &RenderEventStream,
    page_display_lists: &mut [PageDisplayList],
) {
    let missing_graphic_diagnostics = events
        .events
        .iter()
        .filter_map(|envelope| match &envelope.event {
            RenderEvent::Diagnostic(diagnostic) => diagnostic
                .missing_graphic_asset_ref()
                .map(|asset_ref| (asset_ref.to_string(), diagnostic.message.clone())),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();

    let mut any_diagnostic_hash_changed = false;
    for page in page_display_lists.iter_mut() {
        let mut diagnostic_hash_input = String::new();
        for op in &mut page.ops {
            let DrawOp::Image(image) = op else {
                continue;
            };
            if let Some(message) = missing_graphic_diagnostics.get(&image.asset_ref) {
                image.diagnostic = Some(message.clone());
            }
            if let Some(diagnostic) = &image.diagnostic {
                diagnostic_hash_input.push('\u{1f}');
                diagnostic_hash_input.push_str(&image.asset_ref);
                diagnostic_hash_input.push('\u{1e}');
                diagnostic_hash_input.push_str(diagnostic);
            }
        }
        if !diagnostic_hash_input.is_empty() {
            page.content_hash =
                blake3::hash(format!("{}{}", page.content_hash, diagnostic_hash_input).as_bytes())
                    .to_hex()
                    .to_string();
            any_diagnostic_hash_changed = true;
        }
    }

    if any_diagnostic_hash_changed {
        let mut page_content_occurrences = BTreeMap::<String, usize>::new();
        for page in page_display_lists.iter_mut() {
            let occurrence = page_content_occurrences
                .entry(page.content_hash.clone())
                .or_default();
            page.page_id = blake3::hash(
                format!(
                    "display-list:{}:{}:{}:{}",
                    page.content_hash, page.width_pt, page.height_pt, occurrence
                )
                .as_bytes(),
            )
            .to_hex()
            .to_string();
            *occurrence += 1;
        }
    }
}

fn map_missing_graphic_render_diagnostic(envelope: &RenderEventEnvelope) -> Option<Diagnostic> {
    let RenderEvent::Diagnostic(render_diagnostic) = &envelope.event else {
        return None;
    };
    render_diagnostic.missing_graphic_asset_ref()?;
    Some(Diagnostic {
        level: DiagnosticLevel::Warning,
        file: match &envelope.meta.source.primary {
            ProvenanceSpan::File(span) => Some(span.path.to_string()),
            ProvenanceSpan::Generated(_) => None,
        },
        line: None,
        message: render_diagnostic.message.clone(),
    })
}

fn read_graphic_asset(root: &Utf8Path, asset_ref: &str) -> Option<Vec<u8>> {
    let asset_path = Utf8Path::new(asset_ref);
    let resolved_path = if asset_path.is_absolute() {
        asset_path.to_path_buf()
    } else {
        root.join(asset_path)
    };
    fs::read(resolved_path.as_std_path()).ok()
}

// Fragment replay resumes with a different allocation cursor. The renderer
// renumbers every event in stream order in expand_included_pdf_events below.
// Compare everything except that local cursor, without mutating VM snapshots.
fn same_ordered_render_events(left: &[RenderEventEnvelope], right: &[RenderEventEnvelope]) -> bool {
    fn key(envelope: &RenderEventEnvelope) -> impl Eq + '_ {
        let tex_render_model::EventMeta {
            sequence: _,
            source,
            mode_hint,
            confidence,
            producer,
        } = &envelope.meta;
        (&envelope.event, source, mode_hint, confidence, producer)
    }
    left.len() == right.len() && left.iter().map(key).eq(right.iter().map(key))
}

fn expand_included_pdf_events(events: &mut RenderEventStream, root: &Utf8Path) {
    let mut expanded = Vec::with_capacity(events.events.len());
    for envelope in std::mem::take(&mut events.events) {
        let RenderEvent::IncludePdf(graphic) = &envelope.event else {
            expanded.push(envelope);
            continue;
        };
        let Some(bytes) = read_graphic_asset(root, &graphic.path) else {
            expanded.push(envelope);
            continue;
        };
        let Ok(page_count) = pdf_page_count(&bytes) else {
            expanded.push(envelope);
            continue;
        };
        let pages = included_pdf_pages(graphic.options.as_deref(), page_count);
        if pages.is_empty() {
            expanded.push(envelope);
            continue;
        }
        for page in pages {
            let mut page_envelope = envelope.clone();
            let RenderEvent::IncludePdf(page_graphic) = &mut page_envelope.event else {
                unreachable!("cloned included-PDF event changed variant");
            };
            page_graphic.page_selection = Some(GraphicPageSelection {
                page: Some(page),
                pagebox: None,
            });
            expanded.push(page_envelope);
        }
    }
    for (index, envelope) in expanded.iter_mut().enumerate() {
        envelope.meta.sequence = index as u64 + 1;
    }
    events.events = expanded;
}

fn included_pdf_pages(options: Option<&str>, page_count: u32) -> Vec<u32> {
    tex_layout::included_pdf_pages(options, page_count).collect()
}

fn resolve_graphic_asset_materializer(
    request: &GraphicAssetRequest,
    detected_format: Option<GraphicAssetFormat>,
) -> ResolvedGraphicAssetMaterializer {
    match request.source_format.or(detected_format) {
        Some(GraphicAssetFormat::Pdf | GraphicAssetFormat::Eps) => {
            let ghostscript = which::which("gs")
                .ok()
                .map(|program| ResolvedGraphicConverter { program });
            let pdftoppm = (request.source_format == Some(GraphicAssetFormat::Pdf))
                .then(|| which::which("pdftoppm").ok())
                .flatten()
                .map(|program| ResolvedGraphicConverter { program });
            if request.source_format == Some(GraphicAssetFormat::Eps) && ghostscript.is_none() {
                return ResolvedGraphicAssetMaterializer::Source;
            }
            ResolvedGraphicAssetMaterializer::External {
                ghostscript,
                pdftoppm,
            }
        }
        Some(GraphicAssetFormat::Svg) => ResolvedGraphicAssetMaterializer::Svg,
        None if detected_format == Some(GraphicAssetFormat::Svg) => {
            ResolvedGraphicAssetMaterializer::Svg
        }
        _ => ResolvedGraphicAssetMaterializer::Source,
    }
}

fn materialize_display_list_asset(
    request: &GraphicAssetRequest,
    source_bytes: Vec<u8>,
    embedded_assets: &BTreeMap<String, Option<Vec<u8>>>,
    prepared_pdf_form: Option<PreparedPdfForm>,
    materializer: &ResolvedGraphicAssetMaterializer,
) -> Option<(MaterializedGraphicAsset, bool)> {
    match materializer {
        ResolvedGraphicAssetMaterializer::Svg => {
            let materialized = MaterializedGraphicAsset::from_source(request, source_bytes)?;
            Some((
                prepare_svg_materialization(request, materialized, |asset_ref| {
                    embedded_assets.get(asset_ref).cloned().flatten()
                }),
                true,
            ))
        }
        ResolvedGraphicAssetMaterializer::External {
            ghostscript,
            pdftoppm,
            ..
        } => {
            let pdf_form = prepared_pdf_form.or_else(|| {
                (request.source_format == Some(GraphicAssetFormat::Pdf)
                    || GraphicAssetFormat::from_bytes(&source_bytes)
                        == Some(GraphicAssetFormat::Pdf))
                .then(|| prepare_pdf_form(request, &source_bytes).ok())
                .flatten()
            });
            let page = request
                .page_selection
                .as_ref()
                .and_then(|selection| selection.page);
            let pagebox = request
                .page_selection
                .as_ref()
                .and_then(|selection| selection.pagebox.as_deref());
            let converted = ghostscript
                .as_ref()
                .and_then(|converter| {
                    tex_render_gs::convert_pdf_or_eps_asset_to_png_with_cli(
                        converter.program.to_string_lossy().as_ref(),
                        &request.asset_ref,
                        &source_bytes,
                        page,
                        pagebox,
                    )
                    .ok()
                })
                .or_else(|| {
                    let converter = pdftoppm.as_ref()?;
                    tex_render_gs::convert_pdf_asset_to_png_with_pdftoppm(
                        converter.program.to_string_lossy().as_ref(),
                        &request.asset_ref,
                        &source_bytes,
                        page,
                        pagebox,
                    )
                    .ok()
                });
            match (pdf_form, converted) {
                (Some(pdf_form), raster_fallback) => {
                    let mut materialized =
                        MaterializedGraphicAsset::from_source(request, source_bytes)?
                            .with_pdf_form(pdf_form);
                    if let Some(bytes) = raster_fallback {
                        materialized =
                            materialized.with_raster_fallback(bytes, GraphicAssetFormat::Png);
                    }
                    Some((materialized, false))
                }
                (None, Some(bytes)) => Some((
                    MaterializedGraphicAsset::converted(request, bytes, GraphicAssetFormat::Png),
                    false,
                )),
                (None, None) => MaterializedGraphicAsset::from_source(request, source_bytes)
                    .map(|materialized| (materialized, false)),
            }
        }
        ResolvedGraphicAssetMaterializer::Source => {
            MaterializedGraphicAsset::from_source(request, source_bytes)
                .map(|materialized| (materialized, true))
        }
    }
}

impl Display for CompileFailure {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for CompileFailure {}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PageArtifactMeta {
    pub page_id: String,
    pub index: usize,
    pub line_count: usize,
    pub width_pt: u32,
    pub height_pt: u32,
    /// Exact visible dimensions; legacy integer fields remain 72 dpi summaries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natural_size_pt: Option<[f64; 2]>,
    pub content_hash: String,
    pub text_start_utf8: u32,
    pub text_end_utf8: u32,
    #[serde(default)]
    pub pdf_artifact_path: Utf8PathBuf,
    pub source_spans: Vec<ArtifactSourceSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnchangedTail {
    pub previous_rev: u64,
    pub resume_checkpoint_id: String,
    pub previous_page_start: usize,
    pub current_page_start: usize,
    pub page_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArtifactSourceSpan {
    pub file: Utf8PathBuf,
    pub start_utf8: u32,
    pub end_utf8: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArtifactSyncSpan {
    pub file: Utf8PathBuf,
    pub start_utf8: u32,
    pub end_utf8: u32,
    pub output_start_utf8: u32,
    pub output_end_utf8: u32,
    #[serde(default)]
    pub left_px: u32,
    #[serde(default)]
    pub right_px: u32,
    #[serde(default)]
    pub top_px: u32,
    #[serde(default)]
    pub bottom_px: u32,
}

fn default_syncmap_width_pt() -> u32 {
    612
}

// Page-label feedback in long documents can need more than LaTeX's usual three passes.
const MAX_SEMANTIC_AUX_PASSES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PageSyncMapArtifact {
    pub page_id: String,
    pub index: usize,
    #[serde(default = "default_syncmap_width_pt")]
    pub width_pt: u32,
    pub height_pt: u32,
    pub items: Vec<ArtifactSyncSpan>,
}

#[derive(Debug, Clone, PartialEq)]
struct RendererPageState {
    pages: Vec<CheckpointPage>,
    metadata: Vec<PageArtifactMeta>,
    syncmap: Vec<PageSyncMapArtifact>,
}

fn build_renderer_page_state(
    display_lists: &[PageDisplayList],
    pdf_artifact_paths: &BTreeMap<String, Utf8PathBuf>,
    rev: u64,
) -> RendererPageState {
    let mut pages = Vec::with_capacity(display_lists.len());
    let mut metadata = Vec::with_capacity(display_lists.len());
    let mut syncmap = Vec::with_capacity(display_lists.len());
    let mut document_output_offset = 0u32;

    for (index, page) in display_lists.iter().enumerate() {
        let width_pt = page.width_pt.round().max(1.0) as u32;
        let height_pt = page.height_pt.round().max(1.0) as u32;
        let page_output_start = document_output_offset;
        let mut page_output_offset = 0u32;
        let mut line_positions = BTreeSet::new();
        let mut items = Vec::new();

        for op in &page.ops {
            let (source, left, right, top, bottom, output_len) = match op {
                DrawOp::TextRun(run) => {
                    line_positions.insert((run.origin.y * 100.0).round() as i64);
                    (
                        &run.source,
                        run.origin.x,
                        run.origin.x + run.approximate_advance_pt.max(run.size_pt * 0.5),
                        run.origin.y - run.size_pt,
                        run.origin.y + run.size_pt * 0.25,
                        run.text.len().max(1) as u32,
                    )
                }
                DrawOp::Image(image) => (
                    &image.source,
                    image.rect.x,
                    image.rect.x + image.rect.width,
                    image.rect.y,
                    image.rect.y + image.rect.height,
                    1,
                ),
                DrawOp::Save
                | DrawOp::Restore
                | DrawOp::ClipRect(_)
                | DrawOp::Rule(_)
                | DrawOp::LinkAnnotation(_)
                | DrawOp::NamedDestination(_) => continue,
            };
            let source_span = match &source.primary {
                ProvenanceSpan::File(span) => Some(span),
                ProvenanceSpan::Generated(_) => source.related.iter().find_map(|related| {
                    if let ProvenanceSpan::File(span) = &related.span {
                        Some(span)
                    } else {
                        None
                    }
                }),
            };
            let Some(source_span) = source_span else {
                page_output_offset = page_output_offset.saturating_add(output_len + 1);
                continue;
            };
            let output_start_utf8 = page_output_offset;
            let output_end_utf8 = output_start_utf8.saturating_add(output_len);
            let clamp_x = |value: f32| value.max(0.0).min(page.width_pt).round() as u32;
            let clamp_y = |value: f32| value.max(0.0).min(page.height_pt).round() as u32;
            let left_px = clamp_x(left).min(width_pt.saturating_sub(1));
            let right_px = clamp_x(right).min(width_pt).max(left_px.saturating_add(1));
            let top_px = clamp_y(top).min(height_pt.saturating_sub(1));
            let bottom_px = clamp_y(bottom).min(height_pt).max(top_px.saturating_add(1));
            items.push(ArtifactSyncSpan {
                file: source_span.path.clone(),
                start_utf8: source_span.start_utf8,
                end_utf8: source_span.end_utf8,
                output_start_utf8,
                output_end_utf8,
                left_px,
                right_px,
                top_px,
                bottom_px,
            });
            page_output_offset = output_end_utf8.saturating_add(1);
        }

        items.sort_by_key(|item| (item.output_start_utf8, item.top_px, item.left_px));
        let page_output_len = items
            .iter()
            .map(|item| item.output_end_utf8)
            .max()
            .unwrap_or(1);
        let page_output_end = page_output_start.saturating_add(page_output_len);
        let source_spans = page
            .source_spans
            .iter()
            .map(|span| (span.path.clone(), span.start_utf8, span.end_utf8))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|(file, start_utf8, end_utf8)| ArtifactSourceSpan {
                file,
                start_utf8,
                end_utf8,
            })
            .collect();
        let pdf_artifact_path = pdf_artifact_paths
            .get(&page.page_id)
            .cloned()
            .unwrap_or_else(|| Utf8PathBuf::from(format!("rev-{rev}/pages/{}.pdf", page.page_id)));
        pages.push(CheckpointPage {
            page_id: page.page_id.clone(),
            index,
            content_hash: page.content_hash.clone(),
            text_start_utf8: page_output_start,
            text_end_utf8: page_output_end,
        });
        metadata.push(PageArtifactMeta {
            page_id: page.page_id.clone(),
            index,
            line_count: line_positions.len(),
            width_pt,
            height_pt,
            natural_size_pt: None,
            content_hash: page.content_hash.clone(),
            text_start_utf8: page_output_start,
            text_end_utf8: page_output_end,
            pdf_artifact_path,
            source_spans,
        });
        syncmap.push(PageSyncMapArtifact {
            page_id: page.page_id.clone(),
            index,
            width_pt,
            height_pt,
            items,
        });
        document_output_offset = page_output_end.saturating_add(1);
    }

    RendererPageState {
        pages,
        metadata,
        syncmap,
    }
}

fn renderer_unchanged_tail(
    previous_rev: u64,
    previous_pages: &[CheckpointPage],
    current_pages: &[CheckpointPage],
) -> Option<UnchangedTail> {
    let mut page_count = 0usize;
    while page_count < previous_pages.len().min(current_pages.len()) {
        let previous = &previous_pages[previous_pages.len() - page_count - 1];
        let current = &current_pages[current_pages.len() - page_count - 1];
        if previous.page_id != current.page_id || previous.content_hash != current.content_hash {
            break;
        }
        page_count += 1;
    }
    (page_count > 0).then(|| UnchangedTail {
        previous_rev,
        resume_checkpoint_id: String::new(),
        previous_page_start: previous_pages.len() - page_count,
        current_page_start: current_pages.len() - page_count,
        page_count,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DepTrace {
    pub inputs: Vec<Utf8PathBuf>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct StoredSourceTexts {
    files: BTreeMap<Utf8PathBuf, String>,
    #[serde(default)]
    executed_files: BTreeMap<Utf8PathBuf, String>,
    #[serde(default)]
    rewrite_spans: BTreeMap<Utf8PathBuf, Vec<MaterializedRewriteSpan>>,
    #[serde(default)]
    module_traces: Vec<StoredModuleTrace>,
    #[serde(default)]
    module_checkpoints: Vec<StoredModuleCheckpoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct StoredModuleTrace {
    path: Utf8PathBuf,
    #[serde(default)]
    source_start_utf8: u32,
    #[serde(default)]
    source_end_utf8: u32,
    output_start_utf8: u32,
    output_end_utf8: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct StoredModuleCheckpoint {
    #[serde(default)]
    kind: VmModuleCheckpointKind,
    #[serde(alias = "path")]
    module_path: Utf8PathBuf,
    #[serde(default)]
    resume_path: Option<Utf8PathBuf>,
    source_offset_utf8: u32,
    #[serde(default)]
    continuation_stack: Vec<VmReplayFrame>,
    output_start_utf8: u32,
}

#[derive(Debug, Clone)]
struct PreviousInternalBuild {
    rev: u64,
    bundle: CheckpointBundle,
    page_metadata: Vec<PageArtifactMeta>,
    output: String,
    sources: BTreeMap<Utf8PathBuf, String>,
    executed_sources: BTreeMap<Utf8PathBuf, String>,
    rewrite_spans: BTreeMap<Utf8PathBuf, Vec<MaterializedRewriteSpan>>,
    module_traces: Vec<StoredModuleTrace>,
    module_checkpoints: Vec<StoredModuleCheckpoint>,
    semantic_aux: Option<SemanticAux>,
    semantic_aux_payload: Option<Vec<u8>>,
    semantic_aux_concrete_payload: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
struct ShipoutReplayPlan {
    checkpoint: ProjectReplayCheckpoint,
    checkpoint_id: String,
    start_page_index: usize,
    output_prefix: String,
    specificity_rank: u8,
    fallback_reason: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct BuildMeta {
    #[serde(default)]
    trace: crate::compile_trace::CompileTrace,
    aux_sensitive: bool,
    dirty_files: Vec<Utf8PathBuf>,
    start_checkpoint_id: Option<String>,
    start_page_index: usize,
    page_count: usize,
    execution_page_count: usize,
    rebuilt_page_count: usize,
    reused_page_count: usize,
    renderer_page_count: usize,
    renderer_rebuilt_page_count: usize,
    renderer_reused_page_count: usize,
    semantic_pass_count: usize,
    semantic_rerun_count: usize,
    semantic_fixpoint_reached: bool,
    semantic_aux_backdated: bool,
    #[serde(default)]
    checkpoint_writer_policy: SnapshotWritePolicyObservation,
    #[serde(default)]
    checkpoint_attachment_counts: CheckpointAttachmentCounts,
    #[serde(default)]
    checkpoint_suppression_counts: CheckpointSuppressionCounts,
    #[serde(default)]
    checkpoint_write_outcome: CheckpointWriteOutcome,
}

fn save_checkpoint_bundle_observed(
    toplevel: &Utf8Path,
    rev_dir: &Utf8Path,
    checkpoint_path: &Utf8Path,
    checkpoint_bundle: &CheckpointBundle,
) -> Result<CheckpointWriteOutcome, CompileFailure> {
    let (outcome, write_failure) =
        match save_checkpoint_bundle_with_stats(checkpoint_path, checkpoint_bundle) {
            Ok(stats) => (CheckpointWriteOutcome::from(stats), None),
            Err(error) => (
                CheckpointWriteOutcome::Failure {
                    reason: error.reason(),
                },
                Some(format!(
                    "failed to save checkpoints {checkpoint_path} ({:?}): {error}",
                    error.reason()
                )),
            ),
        };
    let outcome_path = rev_dir.join("checkpoint-write-outcome.json");
    let serialized = serde_json::to_vec_pretty(&outcome).map_err(|error| CompileFailure {
        diagnostics: vec![Diagnostic {
            level: DiagnosticLevel::Error,
            file: Some(toplevel.to_string()),
            line: None,
            message: format!("failed to serialize checkpoint write outcome: {error}"),
        }],
        message: format!("failed to serialize checkpoint write outcome: {error}"),
    })?;
    fs::write(outcome_path.as_std_path(), serialized).map_err(|error| CompileFailure {
        diagnostics: vec![Diagnostic {
            level: DiagnosticLevel::Error,
            file: Some(toplevel.to_string()),
            line: None,
            message: format!(
                "failed to write checkpoint outcome {}: {error}",
                outcome_path
            ),
        }],
        message: format!(
            "failed to write checkpoint outcome {}: {error}",
            outcome_path
        ),
    })?;
    if let Some(message) = write_failure {
        return Err(CompileFailure {
            diagnostics: vec![Diagnostic {
                level: DiagnosticLevel::Error,
                file: Some(toplevel.to_string()),
                line: None,
                message: message.clone(),
            }],
            message,
        });
    }
    Ok(outcome)
}

const MAX_SHIPOUT_CHECKPOINT_EVENT_REFS: usize = 250_000;
const LIVE_PREVIEW_CHECKPOINT_POLICY: &str = "live_preview_cold_execution_output_reuse";
const LIVE_PREVIEW_POLICY_MARKER: &str = "live-preview-execution-policy";

fn is_live_preview_revision(build_root: &Utf8Path, rev: u64) -> bool {
    build_root
        .join(format!("rev-{rev}/{LIVE_PREVIEW_POLICY_MARKER}"))
        .exists()
}

fn should_capture_shipout_checkpoints(event_count: usize, page_count: usize) -> bool {
    // In-memory prefixes share one event segment. The frozen durable snapshot
    // format still expands each visible prefix as an array; bound serialization
    // until a separately versioned event-segment store is available.
    event_count
        .checked_mul(page_count)
        .is_some_and(|event_refs| event_refs <= MAX_SHIPOUT_CHECKPOINT_EVENT_REFS)
        || event_count == 0
        || page_count == 0
}

impl DepTrace {
    pub fn from_inputs(inputs: impl IntoIterator<Item = Utf8PathBuf>) -> Self {
        Self {
            inputs: inputs
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        }
    }
}

impl CompilerDriver {
    pub fn new(compiler_bin: Option<String>, compiler_args: Vec<String>) -> Self {
        Self {
            compiler_bin,
            compiler_args,
            preview_artifacts: false,
            tile_paint: None,
        }
    }

    pub(super) fn with_tile_paint(mut self, renderer: &crate::TileRendererConfig) -> Self {
        if matches!(
            renderer,
            crate::TileRendererConfig::GsCli { .. } | crate::TileRendererConfig::GsApi { .. }
        ) {
            self.tile_paint = Some(crate::renderer_paint::TilePaintCache::default());
        }
        self
    }

    /// Reuse immutable published page
    /// artifacts, and defer full PDF export. Live preview neither restores nor
    /// captures/persists durable VM checkpoints. CLI/oracle research callers
    /// keep the eager checkpoint, full-PDF, and debug path unless they opt in.
    pub fn with_preview_artifacts(mut self) -> Self {
        self.preview_artifacts = true;
        self
    }

    /// True if `PreviewSession::stop` ends a compile that is running, and if a preview
    /// is ready before the file of the whole document.
    pub(crate) fn is_engine(&self) -> bool {
        self.compiler_bin.as_deref() == Some(engine_backend::NAME)
    }

    pub async fn compile(&self, request: CompileRequest) -> Result<CompileOutcome, CompileFailure> {
        self.compile_with_previous_revision(request, None, None, None)
            .await
    }

    pub(crate) async fn compile_captured_preview(
        &self,
        request: CompileRequest,
        applied_rev: u64,
        capture: &crate::project_revision::ProjectRevision,
        session: &mut PreviewSession,
    ) -> Result<CompileOutcome, CompileFailure> {
        if !self.preview_artifacts {
            session.project.invalidate();
            return self.compile_for_preview(request, applied_rev).await;
        }
        debug_assert_eq!(request.root, capture.root);
        debug_assert_eq!(request.manifest, capture.manifest);
        if self.compiler_bin.as_deref() == Some(engine_backend::NAME) {
            session.project.invalidate();
            return compile_with_engine(
                &request,
                &capture.sources,
                &mut session.engine,
                &session.stop,
                true,
            )
            .await;
        }
        if self.compiler_bin.as_deref() != Some("internal") {
            session.project.invalidate();
            let mut outcome = self.compile_for_preview(request, applied_rev).await?;
            outcome.page_anchors = crate::page_anchors::collect_external(
                &outcome.pdf_path,
                &capture.root,
                &capture.sources,
                &outcome.page_artifacts,
            )
            .unwrap_or_default();
            return Ok(outcome);
        }
        let consecutive = applied_rev > 0 && request.rev == applied_rev.saturating_add(1);
        if !consecutive || session.revision != applied_rev {
            session.project.invalidate();
        }
        session.revision = request.rev;
        session.resolver = capture.resolver_identity(&request.toplevel);
        let result = self
            .compile_with_previous_revision(
                request,
                Some(if consecutive { applied_rev } else { 0 }),
                Some(applied_rev),
                Some(session),
            )
            .await;
        if result.is_err() {
            session.project.invalidate();
        }
        result
    }

    /// The daemon's dirty hashes describe its last published revision. Do not
    /// resume an intervening successful-but-unpublished build against that readset.
    pub(crate) async fn compile_for_preview(
        &self,
        request: CompileRequest,
        applied_rev: u64,
    ) -> Result<CompileOutcome, CompileFailure> {
        // Recovery across an unpublished/failed revision is deliberately cold.
        // Replay and scanner lookahead do not yet share a complete rollback
        // contract, so even the last-good checkpoint can retain stale effects.
        let reusable_rev = if request.rev == applied_rev.saturating_add(1) {
            applied_rev
        } else {
            0
        };
        self.compile_with_previous_revision(request, Some(reusable_rev), Some(applied_rev), None)
            .await
    }

    async fn compile_with_previous_revision(
        &self,
        request: CompileRequest,
        previous_rev: Option<u64>,
        applied_preview_rev: Option<u64>,
        mut session: Option<&mut PreviewSession>,
    ) -> Result<CompileOutcome, CompileFailure> {
        if self.compiler_bin.as_deref() == Some(engine_backend::NAME) {
            let sources = BTreeMap::new();
            return compile_with_engine(&request, &sources, &mut None, &Arc::default(), false)
                .await;
        }
        let previous_revision_limit = previous_rev.map_or(request.rev, |rev| rev.saturating_add(1));
        let mut trace = crate::compile_trace::TraceClock::new(
            if self.compiler_bin.as_deref() == Some("internal") {
                "internal"
            } else {
                "external"
            },
        );
        let rev_dir = request.build_root.join(format!("rev-{}", request.rev));
        tokio::fs::create_dir_all(rev_dir.as_std_path())
            .await
            .map_err(|error| CompileFailure {
                diagnostics: vec![Diagnostic {
                    level: DiagnosticLevel::Error,
                    file: Some(request.toplevel.to_string()),
                    line: None,
                    message: format!("failed to create build directory: {error}"),
                }],
                message: format!("failed to create build directory {}: {error}", rev_dir),
            })?;

        let main_stem = request.toplevel.file_stem().unwrap_or("main");
        let pdf_path = rev_dir.join(format!("{main_stem}.pdf"));
        let depfile_path = rev_dir.join("deps.mk");
        let fls_path = rev_dir.join(format!("{main_stem}.fls"));

        if self.compiler_bin.as_deref() == Some("internal") {
            if self.preview_artifacts {
                // Absence of checkpoints must never authorize an eager caller
                // to fall through to a revision predating its dirty-input base.
                fs::write(
                    rev_dir.join(LIVE_PREVIEW_POLICY_MARKER),
                    if session.is_some() {
                        "live_preview_in_memory_preamble"
                    } else {
                        LIVE_PREVIEW_CHECKPOINT_POLICY
                    },
                )
                .map_err(|error| CompileFailure {
                    diagnostics: Vec::new(),
                    message: format!("failed to record live preview execution policy: {error}"),
                })?;
            }
            let applied_live_revision = applied_preview_rev
                .is_some_and(|rev| is_live_preview_revision(&request.build_root, rev));
            let live_output_baseline = if self.preview_artifacts || applied_live_revision {
                load_preview_output_baseline(&request.build_root, request.rev, applied_preview_rev)
                    .await
            } else {
                None
            };
            let work_meter = tex_vm::work_metrics::VmWorkMeter::start();
            let bootstrap_scope = tex_bootstrap::build_policy::BootstrapBuildScope::start(
                tex_bootstrap::build_policy::LegacyPdfPolicy::MetadataOnly,
            );
            let world = tex_world::ProjectWorld {
                root: request.root.clone(),
                manifest: request.manifest.clone(),
            };
            let toplevel_source = read_tex_source_lossy(&request.root.join(&request.toplevel))
                .map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!(
                            "failed to read toplevel source {}: {error}",
                            request.root.join(&request.toplevel)
                        ),
                    }],
                    message: format!(
                        "failed to read toplevel source {}: {error}",
                        request.root.join(&request.toplevel)
                    ),
                })?;
            let preamble_key = preamble_key_for_source(&toplevel_source);
            // The durable replay path costs more than execution on the measured
            // edit fixture. The daemon has a separate in-memory preamble.
            // No live build searches durable checkpoints.
            let previous_build = if self.preview_artifacts {
                trace.trace.checkpoint_fallback = Some(LIVE_PREVIEW_CHECKPOINT_POLICY.into());
                None
            } else {
                load_latest_previous_internal_build(&request.build_root, previous_revision_limit)
                    .map_err(|error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!("failed to load prior internal build state: {error}"),
                        }],
                        message: format!("failed to load prior internal build state: {error}"),
                    })?
            };
            let aux_scan =
                scan_project(&request.root, &request.toplevel).map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to scan semantic aux inputs: {error}"),
                    }],
                    message: format!("failed to scan semantic aux inputs: {error}"),
                })?;
            let aux_sensitive = aux_scan.has_table_of_contents
                || aux_scan.has_float_lists
                || aux_scan.has_bibliography_heading
                || !aux_scan.labels.is_empty()
                || !aux_scan.captions.is_empty()
                || !aux_scan.blocks.is_empty()
                || !aux_scan.citations.is_empty()
                || !aux_scan.bibliography_files.is_empty();
            let mut semantic_aux = None::<SemanticAux>;
            let mut converged_live_layout = None;
            let mut materialized_project = None::<MaterializedProject>;
            let mut semantic_pass_count = 0usize;
            let mut semantic_fixpoint_reached = !aux_sensitive;
            let reusable_preamble = previous_build.as_ref().and_then(|previous| {
                select_reusable_preamble(&previous.bundle, &request.changed_files, &preamble_key)
            });
            let reusable_preamble_output_prefix = reusable_preamble
                .as_ref()
                .and_then(|checkpoint| {
                    previous_build.as_ref().and_then(|previous| {
                        previous
                            .output
                            .get(..checkpoint.meta.output_start_utf8 as usize)
                    })
                })
                .unwrap_or("");
            trace.phase("input_and_checkpoint_selection");
            let mut replay_plan = None;
            let (build, preamble_checkpoint, reused_checkpoint_id) = if aux_sensitive {
                let base_snapshot = std::cell::OnceCell::new();
                let mut next_aux = previous_build
                    .as_ref()
                    .and_then(|previous| previous.semantic_aux.clone())
                    .unwrap_or_default();
                let semantic_seed_checkpoint = reusable_preamble
                    .as_ref()
                    .map(|reused_checkpoint| {
                        let snapshot = reused_checkpoint
                            .snapshot_for_restore()
                            .map(|restore| restore.state().clone())
                            .ok_or_else(|| CompileFailure {
                                diagnostics: vec![Diagnostic {
                                    level: DiagnosticLevel::Error,
                                    file: Some(request.toplevel.to_string()),
                                    line: None,
                                    message:
                                        "reusable preamble checkpoint does not carry a snapshot"
                                            .to_string(),
                                }],
                                message: "reusable preamble checkpoint does not carry a snapshot"
                                    .to_string(),
                            })?;
                        Ok::<_, CompileFailure>((
                            ProjectReplayCheckpoint {
                                output_offset_utf8: reused_checkpoint.meta.output_start_utf8,
                                snapshot,
                                resume_path: request.toplevel.clone(),
                                source_offset_utf8: reused_checkpoint.meta.source_offset_utf8,
                                continuation_stack: Vec::new(),
                                render_event_prefix: Default::default(),
                            },
                            reused_checkpoint.meta.checkpoint_id.clone(),
                        ))
                    })
                    .transpose()?;
                let mut final_build = None;
                let mut final_preamble_checkpoint = None;
                let mut final_reused_checkpoint_id = semantic_seed_checkpoint
                    .as_ref()
                    .map(|(_, checkpoint_id)| checkpoint_id.clone());
                for _ in 0..MAX_SEMANTIC_AUX_PASSES {
                    semantic_pass_count += 1;
                    let materialized =
                        materialize_project_for_vm(&request.root, &request.toplevel, &next_aux)
                            .map_err(|error| CompileFailure {
                                diagnostics: vec![Diagnostic {
                                    level: DiagnosticLevel::Error,
                                    file: Some(request.toplevel.to_string()),
                                    line: None,
                                    message: format!(
                                        "failed to materialize semantic aux sources: {error}"
                                    ),
                                }],
                                message: format!(
                                    "failed to materialize semantic aux sources: {error}"
                                ),
                            })?;
                    let (candidate_build, candidate_preamble_checkpoint) = if let Some((
                        checkpoint,
                        _,
                    )) =
                        semantic_seed_checkpoint.as_ref()
                    {
                        (
                                build_project_pdf_from_checkpoint_with_mounts(
                                    &world,
                                    checkpoint,
                                    reusable_preamble_output_prefix,
                                    &materialized.files,
                                )
                                .map_err(|error| CompileFailure {
                                    diagnostics: vec![Diagnostic {
                                        level: DiagnosticLevel::Error,
                                        file: Some(request.toplevel.to_string()),
                                        line: None,
                                        message: format!(
                                            "internal compiler semantic aux replay from preamble checkpoint failed: {error}"
                                        ),
                                    }],
                                    message: format!(
                                        "internal compiler semantic aux replay from preamble checkpoint failed: {error}"
                                    ),
                                })?,
                                checkpoint.clone(),
                            )
                    } else {
                        match session.as_deref_mut() {
                            Some(session) => session.project.run_pdf(
                                &world,
                                session.resolver,
                                &materialized.files,
                            ),
                            None => run_project_pdf_from_base_snapshot_with_mounts(
                                &world,
                                base_snapshot.get_or_init(compile_mini_kernel_snapshot),
                                &materialized.files,
                            ),
                        }
                        .map_err(|error| CompileFailure {
                            diagnostics: vec![Diagnostic {
                                level: DiagnosticLevel::Error,
                                file: Some(request.toplevel.to_string()),
                                line: None,
                                message: format!(
                                    "internal compiler semantic aux build failed: {error}"
                                ),
                            }],
                            message: format!(
                                "internal compiler semantic aux build failed: {error}"
                            ),
                        })?
                    };
                    if has_fatal_internal_diagnostics(&candidate_build.run.diagnostics) {
                        return Err(internal_diagnostics_failure(
                            &request.toplevel,
                            candidate_build,
                        ));
                    }
                    // Aux feedback uses the presentation page builder, including
                    // tall math/graphics and columns, rather than legacy text pages.
                    let candidate_layout =
                        capture_internal_render_ir_from_project_run_with_asset_cache(
                            &request.root,
                            &candidate_build.run,
                            &next_aux,
                            &materialized.rewrite_spans,
                            request.build_root.join("render-asset-cache"),
                            false,
                        )
                        .map_err(|error| CompileFailure {
                            diagnostics: vec![Diagnostic {
                                level: DiagnosticLevel::Error,
                                file: Some(request.toplevel.to_string()),
                                line: None,
                                message: format!(
                                    "semantic aux presentation layout failed: {error}"
                                ),
                            }],
                            message: format!("semantic aux presentation layout failed: {error}"),
                        })?;
                    let derived_aux = derive_aux_from_display_pages(
                        &materialized.scan,
                        &candidate_layout.page_display_lists,
                    );
                    if !derived_aux.equivalent_to(&next_aux) {
                        // Only aux values feed the next pass. Drop this build's
                        // module snapshots, mounts and layout before starting it.
                        next_aux = derived_aux;
                        continue;
                    }
                    // The final live pass has the same mounts, layout, asset
                    // cache and PDF policy. Reuse it only on exact aux equality.
                    if self.preview_artifacts && derived_aux == next_aux {
                        converged_live_layout = Some(candidate_layout);
                    }
                    semantic_aux = Some(derived_aux);
                    materialized_project = Some(materialized);
                    final_build = Some(candidate_build);
                    final_preamble_checkpoint = Some(candidate_preamble_checkpoint);
                    semantic_fixpoint_reached = true;
                    break;
                }
                if !semantic_fixpoint_reached {
                    return Err(CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!(
                                "semantic aux did not reach a fixpoint within {MAX_SEMANTIC_AUX_PASSES} passes"
                            ),
                        }],
                        message: format!(
                            "semantic aux did not reach a fixpoint within {MAX_SEMANTIC_AUX_PASSES} passes"
                        ),
                    });
                }
                if let (Some(previous), Some(materialized), Some((_, seed_checkpoint_id))) = (
                    previous_build.as_ref(),
                    materialized_project.as_ref(),
                    semantic_seed_checkpoint.as_ref(),
                ) {
                    let changed_bibliography_positions = request
                        .changed_files
                        .iter()
                        .filter_map(|path| {
                            materialized
                                .scan
                                .bibliography_files
                                .iter()
                                .position(|input| input == path)
                        })
                        .collect::<Vec<_>>();
                    let skip_shipout_replay_for_multi_bibliography =
                        materialized.scan.bibliography_files.len() > 1
                            && changed_bibliography_positions.iter().copied().any(|index| {
                                index > 0
                                    && (0..index).any(|earlier| {
                                        !changed_bibliography_positions.contains(&earlier)
                                    })
                            });
                    let force_conservative_replay_for_changed_bibliography =
                        !changed_bibliography_positions.is_empty()
                            && previous
                                .semantic_aux
                                .as_ref()
                                .zip(semantic_aux.as_ref())
                                .is_none_or(|(previous_aux, current_aux)| {
                                    !previous_aux.equivalent_to(current_aux)
                                });
                    let changed_bibliography_files =
                        if force_conservative_replay_for_changed_bibliography {
                            request
                                .changed_files
                                .iter()
                                .filter(|path| materialized.scan.bibliography_files.contains(path))
                                .cloned()
                                .collect::<Vec<_>>()
                        } else {
                            Vec::new()
                        };
                    if force_conservative_replay_for_changed_bibliography {
                        let (replayed_build, replayed_preamble_checkpoint) =
                            run_project_pdf_from_base_snapshot_with_mounts(
                                &world,
                                base_snapshot.get_or_init(compile_mini_kernel_snapshot),
                                &materialized.files,
                            )
                            .map_err(|error| CompileFailure {
                                diagnostics: vec![Diagnostic {
                                    level: DiagnosticLevel::Error,
                                    file: Some(request.toplevel.to_string()),
                                    line: None,
                                    message: format!(
                                        "internal compiler semantic aux rebuild from base snapshot failed: {error}"
                                    ),
                                }],
                                message: format!(
                                    "internal compiler semantic aux rebuild from base snapshot failed: {error}"
                                ),
                            })?;
                        if has_fatal_internal_diagnostics(&replayed_build.run.diagnostics) {
                            return Err(internal_diagnostics_failure(
                                &request.toplevel,
                                replayed_build,
                            ));
                        }
                        final_build = Some(replayed_build);
                        final_preamble_checkpoint = Some(replayed_preamble_checkpoint);
                        final_reused_checkpoint_id = None;
                    } else if !skip_shipout_replay_for_multi_bibliography {
                        if let Some(plan) = select_shipout_replay_plan_with_spans(
                            previous,
                            &request.root,
                            &request.toplevel,
                            &request.changed_files,
                            Some(&materialized.files),
                            Some(&materialized.rewrite_spans),
                            (!changed_bibliography_files.is_empty())
                                .then_some(changed_bibliography_files.as_slice()),
                        )
                        .map_err(|error| CompileFailure {
                            diagnostics: vec![Diagnostic {
                                level: DiagnosticLevel::Error,
                                file: Some(request.toplevel.to_string()),
                                line: None,
                                message: format!(
                                    "failed to choose semantic aux shipout replay checkpoint: {error}"
                                ),
                            }],
                            message: format!(
                                "failed to choose semantic aux shipout replay checkpoint: {error}"
                            ),
                        })? {
                            if let Some(reason) = plan.fallback_reason {
                                trace.trace.checkpoint_fallback.get_or_insert_with(|| reason.to_string());
                            }
                            if plan.checkpoint_id != *seed_checkpoint_id {
                                let replayed_build = build_project_pdf_from_checkpoint_with_mounts(
                                    &world,
                                    &plan.checkpoint,
                                    &plan.output_prefix,
                                    &materialized.files,
                                );
                                // The converged aux pass used exactly these mounts. A
                                // later checkpoint is only an optimization, never an
                                // authority for replacing already observed output.
                                let converged = &final_build.as_ref().expect("converged aux pass").run;
                                match replayed_build {
                                    Ok(replayed) if replayed.run.output == converged.output
                                        && same_ordered_render_events(
                                            &replayed.run.render_events, &converged.render_events
                                        )
                                        && replayed.run.diagnostics == converged.diagnostics =>
                                    {
                                        replay_plan = Some(plan.clone());
                                        final_build = Some(replayed);
                                        final_reused_checkpoint_id = Some(plan.checkpoint_id.clone());
                                    }
                                    Ok(_) => {
                                        trace.trace.checkpoint_fallback.get_or_insert_with(||
                                            "shipout_replay_differs_from_converged_aux".to_string());
                                    }
                                    Err(_) => {
                                        trace.trace.checkpoint_fallback.get_or_insert_with(||
                                            "shipout_replay_unavailable_after_aux".to_string());
                                    }
                                }
                            }
                        }
                    }
                }
                (
                    final_build.expect("semantic aux build"),
                    final_preamble_checkpoint.expect("semantic aux preamble checkpoint"),
                    final_reused_checkpoint_id,
                )
            } else if let Some(reused_checkpoint) = reusable_preamble.as_ref() {
                let preamble_snapshot = reused_checkpoint
                    .snapshot_for_restore()
                    .map(|restore| restore.state().clone())
                    .ok_or_else(|| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: "reusable preamble checkpoint does not carry a snapshot"
                                .to_string(),
                        }],
                        message: "reusable preamble checkpoint does not carry a snapshot"
                            .to_string(),
                    })?;
                let preamble_checkpoint = ProjectReplayCheckpoint {
                    output_offset_utf8: reused_checkpoint.meta.output_start_utf8,
                    snapshot: preamble_snapshot,
                    resume_path: request.toplevel.clone(),
                    source_offset_utf8: reused_checkpoint.meta.source_offset_utf8,
                    continuation_stack: Vec::new(),
                    render_event_prefix: Default::default(),
                };
                if let Some(previous) = previous_build.as_ref().filter(|previous| {
                    previous
                        .bundle
                        .checkpoints
                        .first()
                        .is_some_and(|checkpoint| checkpoint.meta.boundary_hash == preamble_key)
                }) {
                    if let Some(plan) = select_shipout_replay_plan(
                        previous,
                        &request.root,
                        &request.toplevel,
                        &request.changed_files,
                        None,
                    )
                    .map_err(|error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!("failed to choose shipout replay checkpoint: {error}"),
                        }],
                        message: format!("failed to choose shipout replay checkpoint: {error}"),
                    })? {
                        if let Some(reason) = plan.fallback_reason {
                            trace
                                .trace
                                .checkpoint_fallback
                                .get_or_insert_with(|| reason.to_string());
                        }
                        let build = build_project_pdf_from_checkpoint(
                                &world,
                                &plan.checkpoint,
                                &plan.output_prefix,
                            )
                            .map_err(|error| CompileFailure {
                                diagnostics: vec![Diagnostic {
                                    level: DiagnosticLevel::Error,
                                    file: Some(request.toplevel.to_string()),
                                    line: None,
                                    message: format!(
                                        "internal compiler replay from shipout checkpoint failed: {error}"
                                    ),
                                }],
                                message: format!(
                                    "internal compiler replay from shipout checkpoint failed: {error}"
                                ),
                            })?;
                        replay_plan = Some(plan.clone());
                        (build, preamble_checkpoint, Some(plan.checkpoint_id.clone()))
                    } else {
                        let build =
                                build_project_pdf_from_checkpoint(&world, &preamble_checkpoint, reusable_preamble_output_prefix)
                                    .map_err(|error| CompileFailure {
                                        diagnostics: vec![Diagnostic {
                                            level: DiagnosticLevel::Error,
                                            file: Some(request.toplevel.to_string()),
                                            line: None,
                                            message: format!(
                                                "internal compiler replay from preamble checkpoint failed: {error}"
                                            ),
                                        }],
                                        message: format!(
                                            "internal compiler replay from preamble checkpoint failed: {error}"
                                        ),
                                    })?;
                        (
                            build,
                            preamble_checkpoint,
                            Some(reused_checkpoint.meta.checkpoint_id.clone()),
                        )
                    }
                } else {
                    let build = build_project_pdf_from_checkpoint(
                        &world,
                        &preamble_checkpoint,
                        reusable_preamble_output_prefix,
                    )
                    .map_err(|error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!(
                                "internal compiler replay from preamble checkpoint failed: {error}"
                            ),
                        }],
                        message: format!(
                            "internal compiler replay from preamble checkpoint failed: {error}"
                        ),
                    })?;
                    (
                        build,
                        preamble_checkpoint,
                        Some(reused_checkpoint.meta.checkpoint_id.clone()),
                    )
                }
            } else {
                let (build, preamble_checkpoint) = match session.as_deref_mut() {
                    Some(session) => {
                        session
                            .project
                            .run_pdf(&world, session.resolver, &BTreeMap::new())
                    }
                    None => {
                        run_project_pdf_from_base_snapshot(&world, &compile_mini_kernel_snapshot())
                    }
                }
                .map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("internal compiler full build failed: {error}"),
                    }],
                    message: format!("internal compiler full build failed: {error}"),
                })?;
                (build, preamble_checkpoint, None)
            };
            trace.phase("execution_aux_and_legacy_layout");
            if has_fatal_internal_diagnostics(&build.run.diagnostics) {
                return Err(internal_diagnostics_failure(&request.toplevel, build));
            }
            let mut internal_diagnostics =
                map_internal_diagnostics(&request.toplevel, &build.run.diagnostics);
            let render_ir_artifact_dir = rev_dir.join("render-ir");
            let prepared_asset_cache_root = request.build_root.join("render-asset-cache");
            let default_semantic_aux = SemanticAux::default();
            let empty_rewrite_spans = BTreeMap::new();
            let aux_view = semantic_aux.as_ref().unwrap_or(&default_semantic_aux);
            let render_ir_capture = if let Some(layout) = converged_live_layout {
                trace.trace.reused_aux_layout = true;
                layout
            } else {
                capture_internal_render_ir_from_project_run_with_asset_cache(
                    &request.root,
                    &build.run,
                    aux_view,
                    materialized_project
                        .as_ref()
                        .map_or(&empty_rewrite_spans, |materialized| {
                            &materialized.rewrite_spans
                        }),
                    &prepared_asset_cache_root,
                    !self.preview_artifacts,
                )
                .map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to build render IR artifacts: {error}"),
                    }],
                    message: format!("failed to build render IR artifacts: {error}"),
                })?
            };
            trace.phase("semantic_layout_assets_and_full_pdf");
            for envelope in &render_ir_capture.events.events {
                if let Some(diagnostic) = map_missing_graphic_render_diagnostic(envelope)
                    && !internal_diagnostics.contains(&diagnostic)
                {
                    internal_diagnostics.push(diagnostic);
                }
            }
            for page in &render_ir_capture.page_display_lists {
                for op in &page.ops {
                    let DrawOp::Image(image) = op else {
                        continue;
                    };
                    let request = GraphicAssetRequest::from(image);
                    let Some(materialized) = render_ir_capture.materialized_assets.get(&request)
                    else {
                        continue;
                    };
                    if materialized.format != GraphicAssetFormat::Eps
                        || materialized.pdf_form.is_some()
                        || materialized.raster_fallback.is_some()
                    {
                        continue;
                    }
                    let diagnostic = Diagnostic {
                        level: DiagnosticLevel::Warning,
                        file: match &image.source.primary {
                            ProvenanceSpan::File(span) => Some(span.path.to_string()),
                            ProvenanceSpan::Generated(_) => None,
                        },
                        line: None,
                        message: format!(
                            "unsupported graphic asset format eps: {}",
                            image.asset_ref
                        ),
                    };
                    if !internal_diagnostics.contains(&diagnostic) {
                        internal_diagnostics.push(diagnostic);
                    }
                }
            }
            if self.preview_artifacts {
                // The viewer/source map consumes display lists. Event/Document IR,
                // duplicate debug SVGs and full PDF are export/diagnostic work.
                fs::create_dir_all(&render_ir_artifact_dir)
                    .and_then(|_| {
                        fs::write(
                            render_ir_artifact_dir.join("page-display-list.json"),
                            serde_json::to_vec(&render_ir_capture.page_display_lists)
                                .expect("display lists serialize"),
                        )
                    })
                    .map_err(|error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!("failed to persist preview display lists: {error}"),
                        }],
                        message: format!("failed to persist preview display lists: {error}"),
                    })?;
            } else {
                render_ir_capture
                    .write_debug_artifacts(&render_ir_artifact_dir)
                    .map_err(|error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!(
                                "failed to write render IR artifacts {}: {error}",
                                render_ir_artifact_dir
                            ),
                        }],
                        message: format!(
                            "failed to write render IR artifacts {}: {error}",
                            render_ir_artifact_dir
                        ),
                    })?;
                fs::write(pdf_path.as_std_path(), &render_ir_capture.display_list_pdf).map_err(
                    |error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!("failed to write internal PDF {}: {error}", pdf_path),
                        }],
                        message: format!("failed to write internal PDF {}: {error}", pdf_path),
                    },
                )?;
            }
            trace.phase("debug_and_full_pdf_export");
            let page_dir = rev_dir.join("pages");
            fs::create_dir_all(page_dir.as_std_path()).map_err(|error| CompileFailure {
                diagnostics: vec![Diagnostic {
                    level: DiagnosticLevel::Error,
                    file: Some(request.toplevel.to_string()),
                    line: None,
                    message: format!("failed to create page artifact dir {}: {error}", page_dir),
                }],
                message: format!("failed to create page artifact dir {}: {error}", page_dir),
            })?;
            let checkpoint_pages = build
                .page_metadata
                .iter()
                .map(|page| CheckpointPage {
                    page_id: page.page_id.clone(),
                    index: page.index,
                    content_hash: page.content_hash.clone(),
                    text_start_utf8: page.text_span.start_utf8,
                    text_end_utf8: page.text_span.end_utf8,
                })
                .collect::<Vec<_>>();
            let unchanged_tail = previous_build.as_ref().and_then(|previous| {
                let tail = find_unchanged_tail(&previous.bundle, &checkpoint_pages)?;
                let all_tail_checkpoints_are_reusable = (0..tail.page_count).all(|offset| {
                    let previous_page_index = tail.previous_page_start + offset;
                    previous
                        .bundle
                        .checkpoints
                        .iter()
                        .find(|checkpoint| {
                            checkpoint.meta.page_index_after == previous_page_index + 1
                        })
                        .and_then(|checkpoint| {
                            replay_checkpoint_from_stored(checkpoint, &request.toplevel)
                        })
                        .is_some()
                });
                all_tail_checkpoints_are_reusable.then_some(UnchangedTail {
                    previous_rev: tail.previous_rev,
                    resume_checkpoint_id: tail.resume_checkpoint_id,
                    previous_page_start: tail.previous_page_start,
                    current_page_start: tail.current_page_start,
                    page_count: tail.page_count,
                })
            });
            let previous_execution_page_hashes = previous_build
                .as_ref()
                .map(|previous| {
                    previous
                        .bundle
                        .pages
                        .iter()
                        .map(|page| (page.page_id.clone(), page.content_hash.clone()))
                        .collect::<BTreeMap<_, _>>()
                })
                .unwrap_or_default();
            let execution_reused_page_count = checkpoint_pages
                .iter()
                .filter(|page| {
                    previous_execution_page_hashes
                        .get(&page.page_id)
                        .is_some_and(|hash| hash == &page.content_hash)
                })
                .count();
            let execution_rebuilt_page_count = checkpoint_pages
                .len()
                .saturating_sub(execution_reused_page_count);
            let mut executed_sources = BTreeMap::new();
            if let Some(materialized) = materialized_project.as_ref() {
                executed_sources.extend(materialized.files.clone());
            } else {
                executed_sources.insert(request.toplevel.clone(), toplevel_source.clone());
                for path in &build.run.loaded_modules {
                    let full_path = request.root.join(path);
                    if !full_path.exists() {
                        continue;
                    }
                    if let Ok(source) = read_tex_source_lossy(&full_path) {
                        executed_sources.insert(path.clone(), source);
                    }
                }
            }
            let mut current_sources = executed_sources.clone();
            if let Some(previous) = previous_build.as_ref() {
                for path in previous.executed_sources.keys() {
                    if current_sources.contains_key(path) {
                        continue;
                    }
                    let full_path = request.root.join(path);
                    if !full_path.exists() {
                        continue;
                    }
                    if let Ok(source) = read_tex_source_lossy(&full_path) {
                        current_sources.insert(path.clone(), source);
                    }
                }
            }
            // Equal page output does not establish equal continuation state.
            // In particular, a comment-only edit can leave the pixels unchanged
            // while moving every source span captured inside a VM snapshot.
            // Reuse the output tail freely, but recapture its checkpoints until
            // the complete consumed source and aux inputs are unchanged.
            let checkpoint_tail = unchanged_tail.as_ref().filter(|_| {
                previous_build.as_ref().is_some_and(|previous| {
                    previous.executed_sources == executed_sources
                        && previous.semantic_aux == semantic_aux
                        && request
                            .changed_files
                            .iter()
                            .all(|path| previous.sources.contains_key(path))
                        && previous.sources.iter().all(|(path, source)| {
                            read_tex_source_lossy(&request.root.join(path))
                                .is_ok_and(|current| current == *source)
                        })
                })
            });
            if unchanged_tail.is_some() && checkpoint_tail.is_none() {
                trace
                    .trace
                    .checkpoint_fallback
                    .get_or_insert_with(|| "output_tail_requires_checkpoint_recapture".into());
            }
            if applied_live_revision && !self.preview_artifacts {
                trace.trace.checkpoint_fallback =
                    Some("previous_live_preview_has_no_execution_checkpoint".into());
            }
            let previous_renderer_revision = live_output_baseline
                .as_ref()
                .map(|(rev, _)| *rev)
                .or_else(|| previous_build.as_ref().map(|previous| previous.rev));
            let previous_renderer_metadata = if let Some((_, metadata)) = live_output_baseline {
                metadata
            } else {
                previous_build
                    .as_ref()
                    .map(|previous| {
                        load_page_artifact_metadata(
                            &request
                                .build_root
                                .join(format!("rev-{}/page-metadata.json", previous.rev)),
                        )
                    })
                    .transpose()
                    .map_err(|error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!(
                                "failed to load prior renderer page metadata: {error}"
                            ),
                        }],
                        message: format!("failed to load prior renderer page metadata: {error}"),
                    })?
                    .unwrap_or_default()
            };
            let previous_renderer_pages = previous_renderer_metadata
                .iter()
                .map(|page| CheckpointPage {
                    page_id: page.page_id.clone(),
                    index: page.index,
                    content_hash: page.content_hash.clone(),
                    text_start_utf8: page.text_start_utf8,
                    text_end_utf8: page.text_end_utf8,
                })
                .collect::<Vec<_>>();
            let previous_reusable_pages = previous_renderer_revision.map(|rev| {
                (
                    rev,
                    previous_renderer_metadata
                        .iter()
                        .map(|page| (page.page_id.clone(), page))
                        .collect::<BTreeMap<_, _>>(),
                )
            });
            let mut page_artifacts = Vec::with_capacity(render_ir_capture.page_display_lists.len());
            let mut page_pdf_paths = BTreeMap::new();
            let mut renderer_reused_page_count = 0usize;
            let mut renderer_rebuilt_page_count = 0usize;
            for page in &render_ir_capture.page_display_lists {
                let reused_artifact =
                    previous_reusable_pages
                        .as_ref()
                        .and_then(|(previous_rev, pages)| {
                            let previous_page = pages.get(&page.page_id)?;
                            if previous_page.content_hash != page.content_hash {
                                return None;
                            }
                            // A reused page may still belong to a much older revision.
                            // Metadata, rather than the last build number, owns that path.
                            let pdf_path = if previous_page.pdf_artifact_path.as_str().is_empty() {
                                Utf8PathBuf::from(format!(
                                    "rev-{previous_rev}/pages/{}.pdf",
                                    page.page_id
                                ))
                            } else {
                                previous_page.pdf_artifact_path.clone()
                            };
                            let (owner, relative_path) =
                                pdf_path.as_str().strip_prefix("rev-")?.split_once('/')?;
                            let owner_rev = owner.parse::<u64>().ok()?;
                            if relative_path != format!("pages/{}.pdf", page.page_id)
                                || !request.build_root.join(&pdf_path).is_file()
                                || !request
                                    .build_root
                                    .join(pdf_path.with_extension("svg"))
                                    .is_file()
                            {
                                return None;
                            }
                            Some((owner_rev, pdf_path))
                        });
                if let Some((owner_rev, pdf_path)) = reused_artifact {
                    renderer_reused_page_count += 1;
                    page_pdf_paths.insert(page.page_id.clone(), pdf_path);
                    page_artifacts.push(PagePreviewArtifact {
                        page_id: page.page_id.clone(),
                        pdf_url: viewer_prefixed_path(&format!(
                            "/artifacts/rev/{owner_rev}/pages/{}.pdf",
                            page.page_id
                        )),
                        svg_url: Some(viewer_prefixed_path(&format!(
                            "/artifacts/rev/{owner_rev}/pages/{}.svg",
                            page.page_id
                        ))),
                    });
                    continue;
                }

                renderer_rebuilt_page_count += 1;
                let page_path = page_dir.join(format!("{}.pdf", page.page_id));
                let page_pdf = render_display_list_pdf_with_materialized_assets_and_tex_fonts(
                    std::slice::from_ref(page),
                    |asset_request| {
                        render_ir_capture
                            .materialized_assets
                            .get(asset_request)
                            .cloned()
                    },
                );
                let page_svg_path = page_dir.join(format!("{}.svg", page.page_id));
                let page_svg =
                    render_display_list_svg_with_materialized_assets(page, |asset_request| {
                        render_ir_capture
                            .materialized_assets
                            .get(asset_request)
                            .cloned()
                    });
                fs::write(page_path.as_std_path(), &page_pdf).map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to write page artifact {}: {error}", page_path),
                    }],
                    message: format!("failed to write page artifact {}: {error}", page_path),
                })?;
                fs::write(page_svg_path.as_std_path(), page_svg).map_err(|error| {
                    CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!(
                                "failed to write page svg artifact {}: {error}",
                                page_svg_path
                            ),
                        }],
                        message: format!(
                            "failed to write page svg artifact {}: {error}",
                            page_svg_path
                        ),
                    }
                })?;
                if let Some(cache) = &self.tile_paint {
                    cache.record(page_path.as_str(), page);
                }
                page_pdf_paths.insert(
                    page.page_id.clone(),
                    Utf8PathBuf::from(format!("rev-{}/pages/{}.pdf", request.rev, page.page_id)),
                );
                page_artifacts.push(PagePreviewArtifact {
                    page_id: page.page_id.clone(),
                    pdf_url: viewer_prefixed_path(&format!(
                        "/artifacts/rev/{}/pages/{}.pdf",
                        request.rev, page.page_id
                    )),
                    svg_url: Some(viewer_prefixed_path(&format!(
                        "/artifacts/rev/{}/pages/{}.svg",
                        request.rev, page.page_id
                    ))),
                });
            }
            let renderer_state = build_renderer_page_state(
                &render_ir_capture.page_display_lists,
                &page_pdf_paths,
                request.rev,
            );
            // A reused PDF can have different provenance in this revision.
            let page_anchors = crate::page_anchors::collect(
                &render_ir_capture.page_display_lists,
                &render_ir_capture.source_files,
            );
            let renderer_tail = previous_renderer_revision.and_then(|rev| {
                renderer_unchanged_tail(rev, &previous_renderer_pages, &renderer_state.pages)
            });
            if self.preview_artifacts {
                crate::pdf_export::write_recipe(
                    &request.build_root,
                    request.rev,
                    &pdf_path,
                    &renderer_state.metadata,
                )
                .map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to persist PDF export recipe: {error}"),
                    }],
                    message: format!("failed to persist PDF export recipe: {error}"),
                })?;
            }
            trace.phase("page_export_and_output_diff");
            let (checkpoint_bundle, checkpoint_suppression_counts) = if self.preview_artifacts {
                (None, CheckpointSuppressionCounts::default())
            } else {
                let shipout_checkpoints = if !should_capture_shipout_checkpoints(
                    build.run.render_events.len(),
                    build.page_metadata.len(),
                ) {
                    trace
                        .trace
                        .checkpoint_fallback
                        .get_or_insert_with(|| "durable_event_prefix_serialization_budget".into());
                    Vec::new()
                } else if let Some(plan) = replay_plan.as_ref() {
                    let previous = previous_build.as_ref().ok_or_else(|| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: "missing previous build state for shipout replay".to_string(),
                        }],
                        message: "missing previous build state for shipout replay".to_string(),
                    })?;
                    let mut checkpoints = Vec::with_capacity(build.page_metadata.len());
                    for page_index in 0..plan.start_page_index {
                        let stored = previous
                            .bundle
                            .checkpoints
                            .iter()
                            .find(|checkpoint| checkpoint.meta.page_index_after == page_index + 1)
                            .and_then(|checkpoint| {
                                replay_checkpoint_from_stored(checkpoint, &request.toplevel)
                            })
                            .ok_or_else(|| CompileFailure {
                                diagnostics: vec![Diagnostic {
                                    level: DiagnosticLevel::Error,
                                    file: Some(request.toplevel.to_string()),
                                    line: None,
                                    message: format!(
                                        "missing reusable shipout snapshot for page checkpoint {}",
                                        page_index + 1
                                    ),
                                }],
                                message: format!(
                                    "missing reusable shipout snapshot for page checkpoint {}",
                                    page_index + 1
                                ),
                            })?;
                        checkpoints.push(stored);
                    }
                    let capture_end = checkpoint_tail
                        .map(|tail| tail.current_page_start.max(plan.start_page_index))
                        .unwrap_or(build.page_metadata.len());
                    let mut captured = capture_page_checkpoints_with_mounts(
                        &world,
                        &plan.checkpoint,
                        plan.output_prefix.len() as u32,
                        &build.page_metadata[plan.start_page_index..capture_end],
                        &build.run.render_events,
                        materialized_project.as_ref().map(|project| &project.files),
                    )
                    .map_err(|error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!("failed to capture replay checkpoints: {error}"),
                        }],
                        message: format!("failed to capture replay checkpoints: {error}"),
                    })?;
                    checkpoints.append(&mut captured);
                    if let Some(tail) = checkpoint_tail {
                        for current_page_index in capture_end..build.page_metadata.len() {
                            let previous_page_index = tail.previous_page_start + current_page_index
                                - tail.current_page_start;
                            let stored = previous
                                .bundle
                                .checkpoints
                                .iter()
                                .find(|checkpoint| {
                                    checkpoint.meta.page_index_after == previous_page_index + 1
                                })
                                .ok_or_else(|| CompileFailure {
                                    diagnostics: vec![Diagnostic {
                                        level: DiagnosticLevel::Error,
                                        file: Some(request.toplevel.to_string()),
                                        line: None,
                                        message: format!(
                                            "missing reusable unchanged-tail checkpoint {}",
                                            previous_page_index + 1
                                        ),
                                    }],
                                    message: format!(
                                        "missing reusable unchanged-tail checkpoint {}",
                                        previous_page_index + 1
                                    ),
                                })?;
                            let mut reused = replay_checkpoint_from_stored(stored, &request.toplevel)
                            .ok_or_else(|| CompileFailure {
                            diagnostics: vec![Diagnostic {
                                level: DiagnosticLevel::Error,
                                file: Some(request.toplevel.to_string()),
                                line: None,
                                message: format!(
                                    "missing reusable unchanged-tail snapshot for checkpoint {}",
                                    previous_page_index + 1
                                ),
                            }],
                            message: format!(
                                "missing reusable unchanged-tail snapshot for checkpoint {}",
                                previous_page_index + 1
                            ),
                        })?;
                            rebase_reused_shipout_checkpoint(
                                &previous.sources,
                                &previous.module_traces,
                                &previous.module_checkpoints,
                                &current_sources,
                                &previous.page_metadata,
                                previous_page_index,
                                &build.page_metadata,
                                current_page_index,
                                &mut reused,
                            );
                            checkpoints.push(reused);
                        }
                    }
                    checkpoints
                } else {
                    let capture_end = checkpoint_tail
                        .map(|tail| tail.current_page_start)
                        .unwrap_or(build.page_metadata.len());
                    let mut checkpoints = capture_page_checkpoints_with_mounts(
                        &world,
                        &preamble_checkpoint,
                        0,
                        &build.page_metadata[..capture_end],
                        &build.run.render_events,
                        materialized_project.as_ref().map(|project| &project.files),
                    )
                    .map_err(|error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!("failed to capture page checkpoints: {error}"),
                        }],
                        message: format!("failed to capture page checkpoints: {error}"),
                    })?;
                    if let Some((previous, tail)) = previous_build.as_ref().zip(checkpoint_tail) {
                        for current_page_index in capture_end..build.page_metadata.len() {
                            let previous_page_index = tail.previous_page_start + current_page_index
                                - tail.current_page_start;
                            let stored = previous
                                .bundle
                                .checkpoints
                                .iter()
                                .find(|checkpoint| {
                                    checkpoint.meta.page_index_after == previous_page_index + 1
                                })
                                .ok_or_else(|| CompileFailure {
                                    diagnostics: vec![Diagnostic {
                                        level: DiagnosticLevel::Error,
                                        file: Some(request.toplevel.to_string()),
                                        line: None,
                                        message: format!(
                                            "missing reusable unchanged-tail checkpoint {}",
                                            previous_page_index + 1
                                        ),
                                    }],
                                    message: format!(
                                        "missing reusable unchanged-tail checkpoint {}",
                                        previous_page_index + 1
                                    ),
                                })?;
                            let mut reused = replay_checkpoint_from_stored(stored, &request.toplevel)
                            .ok_or_else(|| CompileFailure {
                            diagnostics: vec![Diagnostic {
                                level: DiagnosticLevel::Error,
                                file: Some(request.toplevel.to_string()),
                                line: None,
                                message: format!(
                                    "missing reusable unchanged-tail snapshot for checkpoint {}",
                                    previous_page_index + 1
                                ),
                            }],
                            message: format!(
                                "missing reusable unchanged-tail snapshot for checkpoint {}",
                                previous_page_index + 1
                            ),
                        })?;
                            rebase_reused_shipout_checkpoint(
                                &previous.sources,
                                &previous.module_traces,
                                &previous.module_checkpoints,
                                &current_sources,
                                &previous.page_metadata,
                                previous_page_index,
                                &build.page_metadata,
                                current_page_index,
                                &mut reused,
                            );
                            checkpoints.push(reused);
                        }
                    }
                    checkpoints
                };
                let checkpoint_build = build_checkpoint_bundle_with_shipouts_and_stats(
                    request.rev,
                    &preamble_checkpoint.snapshot,
                    &preamble_key,
                    preamble_checkpoint.source_offset_utf8,
                    &checkpoint_pages,
                    &shipout_checkpoints
                        .iter()
                        .map(|checkpoint| ShipoutCheckpoint {
                            snapshot: checkpoint.snapshot.clone(),
                            source_offset_utf8: checkpoint.source_offset_utf8,
                            resume_path: Some(checkpoint.resume_path.clone()),
                            continuation_stack: checkpoint.continuation_stack.clone(),
                        })
                        .collect::<Vec<_>>(),
                    &build
                        .run
                        .module_checkpoints
                        .iter()
                        .map(|checkpoint| InputBoundaryCheckpoint {
                            kind: checkpoint.kind,
                            module_path: checkpoint.module_path.clone(),
                            resume_path: checkpoint.resume_path.clone(),
                            source_offset_utf8: checkpoint.source_offset_utf8,
                            continuation_stack: checkpoint.continuation_stack.clone(),
                            output_start_utf8: checkpoint.output_start_utf8,
                            page_index_after: build
                                .page_metadata
                                .iter()
                                .find(|page| page.text_span.end_utf8 > checkpoint.output_start_utf8)
                                .map(|page| page.index)
                                .unwrap_or_default(),
                            snapshot: checkpoint.snapshot.clone(),
                        })
                        .collect::<Vec<_>>(),
                )
                .map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to build checkpoint bundle: {error}"),
                    }],
                    message: format!("failed to build checkpoint bundle: {error}"),
                })?;
                let mut checkpoint_bundle = checkpoint_build.bundle;
                if let Some(stored_preamble) = checkpoint_bundle.checkpoints.first_mut() {
                    stored_preamble.meta.output_start_utf8 = preamble_checkpoint.output_offset_utf8;
                }
                let checkpoint_suppression_counts = checkpoint_build.suppression_counts;
                (Some(checkpoint_bundle), checkpoint_suppression_counts)
            };
            let execution_page_metadata = build
                .page_metadata
                .iter()
                .map(|page| PageArtifactMeta {
                    page_id: page.page_id.clone(),
                    index: page.index,
                    line_count: page.line_count,
                    width_pt: page.width_pt.round() as u32,
                    height_pt: page.height_pt.round() as u32,
                    natural_size_pt: None,
                    content_hash: page.content_hash.clone(),
                    text_start_utf8: page.text_span.start_utf8,
                    text_end_utf8: page.text_span.end_utf8,
                    pdf_artifact_path: Utf8PathBuf::new(),
                    source_spans: page
                        .source_spans
                        .iter()
                        .map(|span| ArtifactSourceSpan {
                            file: span.file.clone(),
                            start_utf8: span.start_utf8,
                            end_utf8: span.end_utf8,
                        })
                        .collect(),
                })
                .collect::<Vec<_>>();
            let RendererPageState {
                pages: renderer_pages,
                metadata: page_metadata,
                syncmap: page_syncmap,
            } = renderer_state;
            let serialized_page_metadata =
                serde_json::to_vec_pretty(&page_metadata).map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to serialize page metadata: {error}"),
                    }],
                    message: format!("failed to serialize page metadata: {error}"),
                })?;
            let serialized_execution_page_metadata =
                serde_json::to_vec_pretty(&execution_page_metadata).map_err(|error| {
                    CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!(
                                "failed to serialize execution page metadata: {error}"
                            ),
                        }],
                        message: format!("failed to serialize execution page metadata: {error}"),
                    }
                })?;
            let serialized_page_syncmap =
                serde_json::to_vec_pretty(&page_syncmap).map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to serialize page syncmap: {error}"),
                    }],
                    message: format!("failed to serialize page syncmap: {error}"),
                })?;
            let page_metadata_path = rev_dir.join("page-metadata.json");
            fs::write(page_metadata_path.as_std_path(), serialized_page_metadata).map_err(
                |error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!(
                            "failed to write page metadata {}: {error}",
                            page_metadata_path
                        ),
                    }],
                    message: format!(
                        "failed to write page metadata {}: {error}",
                        page_metadata_path
                    ),
                },
            )?;
            let execution_page_metadata_path = rev_dir.join("execution-page-metadata.json");
            fs::write(
                execution_page_metadata_path.as_std_path(),
                serialized_execution_page_metadata,
            )
            .map_err(|error| CompileFailure {
                diagnostics: vec![Diagnostic {
                    level: DiagnosticLevel::Error,
                    file: Some(request.toplevel.to_string()),
                    line: None,
                    message: format!(
                        "failed to write execution page metadata {}: {error}",
                        execution_page_metadata_path
                    ),
                }],
                message: format!(
                    "failed to write execution page metadata {}: {error}",
                    execution_page_metadata_path
                ),
            })?;
            let page_syncmap_path = rev_dir.join("page-syncmap.json");
            fs::write(page_syncmap_path.as_std_path(), serialized_page_syncmap).map_err(
                |error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!(
                            "failed to write page syncmap {}: {error}",
                            page_syncmap_path
                        ),
                    }],
                    message: format!(
                        "failed to write page syncmap {}: {error}",
                        page_syncmap_path
                    ),
                },
            )?;
            let output_path = rev_dir.join("output.txt");
            fs::write(output_path.as_std_path(), &build.run.output).map_err(|error| {
                CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to write replay output {}: {error}", output_path),
                    }],
                    message: format!("failed to write replay output {}: {error}", output_path),
                }
            })?;
            let page_patches = previous_renderer_revision
                .map(|_| {
                    plan_page_patches(
                        &previous_renderer_pages,
                        &renderer_pages,
                        &page_artifacts,
                        renderer_tail.as_ref(),
                    )
                })
                .unwrap_or_default();
            let checkpoint_path = rev_dir.join("checkpoints.json");
            let checkpoint_write_outcome = if let Some(bundle) = checkpoint_bundle.as_ref() {
                save_checkpoint_bundle_observed(
                    &request.toplevel,
                    &rev_dir,
                    &checkpoint_path,
                    bundle,
                )?
            } else {
                CheckpointWriteOutcome::NotAttempted
            };
            let mut tracked_inputs = materialized_project
                .as_ref()
                .map(|materialized| materialized.tracked_inputs.clone())
                .unwrap_or_else(|| {
                    let mut tracked_inputs = build.run.loaded_modules.clone();
                    tracked_inputs.push(request.toplevel.clone());
                    tracked_inputs
                });
            // Streams need not be loaded modules. Keep the captured file in
            // the daemon's dirty-input set even after a preamble cache hit.
            if let Some(session) = session.as_deref_mut() {
                tracked_inputs.extend(session.project.take_stream_inputs());
            }
            tracked_inputs.extend(
                render_ir_capture
                    .events
                    .events
                    .iter()
                    .filter_map(|envelope| {
                        let graphic = match &envelope.event {
                            RenderEvent::GraphicRef(graphic) | RenderEvent::IncludePdf(graphic) => {
                                graphic
                            }
                            _ => return None,
                        };
                        normalize_relative_path(Utf8Path::new(&graphic.path)).ok()
                    }),
            );
            tracked_inputs.sort();
            tracked_inputs.dedup();
            let source_texts_path = rev_dir.join("sources.json");
            let empty_rewrite_spans = BTreeMap::new();
            save_source_texts(
                &source_texts_path,
                &request.root,
                &tracked_inputs,
                &executed_sources,
                materialized_project
                    .as_ref()
                    .map(|materialized| &materialized.rewrite_spans)
                    .unwrap_or(&empty_rewrite_spans),
                &build
                    .run
                    .module_traces
                    .iter()
                    .map(|trace| StoredModuleTrace {
                        path: trace.path.clone(),
                        source_start_utf8: trace.source_start_utf8,
                        source_end_utf8: trace.source_end_utf8,
                        output_start_utf8: trace.output_start_utf8,
                        output_end_utf8: trace.output_end_utf8,
                    })
                    .collect::<Vec<_>>(),
                &build
                    .run
                    .module_checkpoints
                    .iter()
                    .map(|checkpoint| StoredModuleCheckpoint {
                        kind: checkpoint.kind,
                        module_path: checkpoint.module_path.clone(),
                        resume_path: checkpoint.resume_path.clone(),
                        source_offset_utf8: checkpoint.source_offset_utf8,
                        continuation_stack: checkpoint.continuation_stack.clone(),
                        output_start_utf8: checkpoint.output_start_utf8,
                    })
                    .collect::<Vec<_>>(),
            )
            .map_err(|error| CompileFailure {
                diagnostics: vec![Diagnostic {
                    level: DiagnosticLevel::Error,
                    file: Some(request.toplevel.to_string()),
                    line: None,
                    message: format!(
                        "failed to save source snapshots {}: {error}",
                        source_texts_path
                    ),
                }],
                message: format!(
                    "failed to save source snapshots {}: {error}",
                    source_texts_path
                ),
            })?;
            let mut semantic_aux_backdated = false;
            if let Some(aux) = semantic_aux.as_ref() {
                let aux_path = rev_dir.join("aux.json");
                let concrete_aux_path = rev_dir.join("semantic.aux");
                let previous_aux_payload = previous_build
                    .as_ref()
                    .and_then(|previous| previous.semantic_aux_payload.as_deref());
                let previous_concrete_aux_payload = previous_build
                    .as_ref()
                    .and_then(|previous| previous.semantic_aux_concrete_payload.as_deref());
                let aux_payload =
                    serialize_semantic_aux_backdated_with_previous(previous_aux_payload, aux)
                        .map_err(|error| CompileFailure {
                            diagnostics: vec![Diagnostic {
                                level: DiagnosticLevel::Error,
                                file: Some(request.toplevel.to_string()),
                                line: None,
                                message: format!("failed to serialize semantic aux: {error}"),
                            }],
                            message: format!("failed to serialize semantic aux: {error}"),
                        })?;
                semantic_aux_backdated = previous_aux_payload
                    .is_some_and(|previous_payload| previous_payload == aux_payload.as_slice());
                fs::write(aux_path.as_std_path(), aux_payload).map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to write semantic aux {}: {error}", aux_path),
                    }],
                    message: format!("failed to write semantic aux {}: {error}", aux_path),
                })?;
                let concrete_aux_payload = serialize_concrete_semantic_aux_backdated_with_previous(
                    previous_concrete_aux_payload,
                    aux,
                )
                .map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to serialize concrete semantic aux: {error}"),
                    }],
                    message: format!("failed to serialize concrete semantic aux: {error}"),
                })?;
                fs::write(concrete_aux_path.as_std_path(), concrete_aux_payload).map_err(
                    |error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!(
                                "failed to write concrete semantic aux {}: {error}",
                                concrete_aux_path
                            ),
                        }],
                        message: format!(
                            "failed to write concrete semantic aux {}: {error}",
                            concrete_aux_path
                        ),
                    },
                )?;
                let semantic_index_path = rev_dir.join("semantic-index.json");
                let semantic_index = derive_semantic_aux_index(
                    materialized_project
                        .as_ref()
                        .map(|materialized| &materialized.scan)
                        .unwrap_or(&aux_scan),
                    aux,
                );
                let semantic_index_payload =
                    serde_json::to_vec_pretty(&semantic_index).map_err(|error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!("failed to serialize semantic aux index: {error}"),
                        }],
                        message: format!("failed to serialize semantic aux index: {error}"),
                    })?;
                fs::write(semantic_index_path.as_std_path(), semantic_index_payload).map_err(
                    |error| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!(
                                "failed to write semantic aux index {}: {error}",
                                semantic_index_path
                            ),
                        }],
                        message: format!(
                            "failed to write semantic aux index {}: {error}",
                            semantic_index_path
                        ),
                    },
                )?;
            }
            trace.phase("checkpoint_reexecution_and_state_persistence");
            let bootstrap_work = bootstrap_scope.snapshot();
            trace.trace.legacy_layout_runs = bootstrap_work.legacy_layout_runs;
            trace.trace.legacy_layout_source_bytes = bootstrap_work.legacy_layout_source_bytes;
            trace.trace.legacy_pdf_exports = bootstrap_work.legacy_pdf_exports;
            trace.trace.legacy_pdf_bytes = bootstrap_work.legacy_pdf_bytes;
            trace.trace.legacy_layout_us = bootstrap_work.legacy_layout_us;
            trace.trace.legacy_pdf_us = bootstrap_work.legacy_pdf_us;
            let work = work_meter.snapshot();
            trace.trace.vm_executions = work.executions;
            trace.trace.dispatched_tokens = work.dispatched_tokens;
            trace.trace.output_mode = "supported_approximate".into();
            trace.trace.full_pdf_exports = usize::from(!self.preview_artifacts);
            trace.trace.debug_artifact_exports = usize::from(!self.preview_artifacts);
            trace.trace.semantic_passes = semantic_pass_count;
            trace.trace.output_pages = renderer_pages.len();
            trace.trace.reused_output_pages = renderer_reused_page_count;
            trace.trace.emitted_render_events = render_ir_capture.events.events.len();
            trace.trace.restored_prefix_source_bytes = replay_plan
                .as_ref()
                .map_or(0, |plan| u64::from(plan.checkpoint.source_offset_utf8));
            if let Some(session) = session {
                let work = session.project.take_reused_work();
                if work.restores > 0 {
                    trace.trace.checkpoint_fallback = None;
                    trace.trace.restored_prefix_source_bytes = work.prefix_bytes;
                    trace.trace.skipped_execution_tokens = Some(work.dispatched_tokens);
                    trace.trace.session_prefix_restores = work.restores;
                }
            }
            let build_meta_path = rev_dir.join("build-meta.json");
            let build_meta = BuildMeta {
                trace: trace.finish(),
                aux_sensitive,
                dirty_files: request.changed_files.clone(),
                start_checkpoint_id: reused_checkpoint_id.clone(),
                start_page_index: replay_plan
                    .as_ref()
                    .map(|plan| plan.start_page_index)
                    .unwrap_or_default(),
                page_count: build.page_metadata.len(),
                execution_page_count: build.page_metadata.len(),
                rebuilt_page_count: execution_rebuilt_page_count,
                reused_page_count: execution_reused_page_count,
                renderer_page_count: renderer_pages.len(),
                renderer_rebuilt_page_count,
                renderer_reused_page_count,
                semantic_pass_count,
                semantic_rerun_count: semantic_pass_count.saturating_sub(1),
                semantic_fixpoint_reached,
                semantic_aux_backdated,
                checkpoint_writer_policy: SNAPSHOT_WRITE_POLICY.into(),
                checkpoint_attachment_counts: checkpoint_bundle
                    .as_ref()
                    .map(CheckpointBundle::attachment_counts)
                    .unwrap_or_default(),
                checkpoint_suppression_counts,
                checkpoint_write_outcome,
            };
            let serialized_build_meta =
                serde_json::to_vec_pretty(&build_meta).map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to serialize build metadata: {error}"),
                    }],
                    message: format!("failed to serialize build metadata: {error}"),
                })?;
            fs::write(build_meta_path.as_std_path(), serialized_build_meta).map_err(|error| {
                CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!(
                            "failed to write build metadata {}: {error}",
                            build_meta_path
                        ),
                    }],
                    message: format!(
                        "failed to write build metadata {}: {error}",
                        build_meta_path
                    ),
                }
            })?;
            return Ok(CompileOutcome {
                pdf_path,
                diagnostics: internal_diagnostics,
                dep_trace: DepTrace::from_inputs(tracked_inputs),
                page_artifacts,
                page_anchors,
                page_metadata: execution_page_metadata,
                renderer_page_metadata: page_metadata,
                reused_checkpoint_id,
                unchanged_tail,
                page_patches,
            });
        }

        let dvi_path = rev_dir.join(format!("{main_stem}.dvi"));
        let ps_path = rev_dir.join(format!("{main_stem}.ps"));
        let mut commands = Vec::new();
        if let Some(compiler_bin) = &self.compiler_bin {
            let mut materialized_args = Vec::with_capacity(self.compiler_args.len());
            for argument in &self.compiler_args {
                materialized_args.push(
                    argument
                        .replace("{root}", request.root.as_str())
                        .replace("{main}", request.toplevel.as_str())
                        .replace("{out_dir}", rev_dir.as_str())
                        .replace("{out_pdf}", pdf_path.as_str())
                        .replace("{depfile}", depfile_path.as_str())
                        .replace("{fls}", fls_path.as_str())
                        .replace("{rev}", &request.rev.to_string()),
                );
            }
            commands.push((
                compiler_bin.clone(),
                materialized_args,
                Some(pdf_path.clone()),
                "PDF",
                false,
            ));
        } else {
            match request.manifest.compiler {
                CompilerMode::PdfLatex => {
                    if let Ok(program) = which::which("tectonic") {
                        commands.push((
                            program.to_string_lossy().into_owned(),
                            vec![
                                "-X".to_string(),
                                "compile".to_string(),
                                "--makefile-rules".to_string(),
                                depfile_path.to_string(),
                                "--keep-logs".to_string(),
                                "--keep-intermediates".to_string(),
                                "--outdir".to_string(),
                                rev_dir.to_string(),
                                request.toplevel.to_string(),
                            ],
                            Some(pdf_path.clone()),
                            "PDF",
                            false,
                        ));
                    } else if let Ok(program) = which::which("pdflatex") {
                        commands.push((
                            program.to_string_lossy().into_owned(),
                            vec![
                                "-no-shell-escape".to_string(),
                                "-interaction=nonstopmode".to_string(),
                                "-halt-on-error".to_string(),
                                "-recorder".to_string(),
                                "-output-directory".to_string(),
                                rev_dir.to_string(),
                                request.toplevel.to_string(),
                            ],
                            Some(pdf_path.clone()),
                            "PDF",
                            true,
                        ));
                    } else {
                        return Err(CompileFailure {
                            diagnostics: vec![Diagnostic {
                                level: DiagnosticLevel::Error,
                                file: Some(request.toplevel.to_string()),
                                line: None,
                                message: "no TeX compiler found; pass --compiler-bin to configure an external oracle compiler".to_string(),
                            }],
                            message: "no TeX compiler found on PATH".to_string(),
                        });
                    }
                }
                CompilerMode::XeLatex => {
                    if let Ok(program) = which::which("xelatex") {
                        commands.push((
                            program.to_string_lossy().into_owned(),
                            vec![
                                "-no-shell-escape".to_string(),
                                "-interaction=nonstopmode".to_string(),
                                "-halt-on-error".to_string(),
                                "-recorder".to_string(),
                                "-output-directory".to_string(),
                                rev_dir.to_string(),
                                request.toplevel.to_string(),
                            ],
                            Some(pdf_path.clone()),
                            "PDF",
                            true,
                        ));
                    } else {
                        return Err(CompileFailure {
                            diagnostics: vec![Diagnostic {
                                level: DiagnosticLevel::Error,
                                file: Some(request.toplevel.to_string()),
                                line: None,
                                message: "xelatex is not installed; pass --compiler-bin to configure a compatible compiler".to_string(),
                            }],
                            message: "xelatex is not installed".to_string(),
                        });
                    }
                }
                CompilerMode::LatexDvipsPs2Pdf => {
                    let latex_program = which::which("latex").map_err(|_| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: "latex is not installed; pass --compiler-bin to configure a compatible compiler".to_string(),
                        }],
                        message: "latex is not installed".to_string(),
                    })?;
                    let dvips_program = which::which("dvips").map_err(|_| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: "dvips is not installed; install a DVI-to-PostScript toolchain or pass --compiler-bin".to_string(),
                        }],
                        message: "dvips is not installed".to_string(),
                    })?;
                    let ps2pdf_program = which::which("ps2pdf").map_err(|_| CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: "ps2pdf is not installed; install a PostScript-to-PDF toolchain or pass --compiler-bin".to_string(),
                        }],
                        message: "ps2pdf is not installed".to_string(),
                    })?;
                    commands.push((
                        latex_program.to_string_lossy().into_owned(),
                        vec![
                            "-no-shell-escape".to_string(),
                            "-interaction=nonstopmode".to_string(),
                            "-halt-on-error".to_string(),
                            "-recorder".to_string(),
                            "-output-directory".to_string(),
                            rev_dir.to_string(),
                            request.toplevel.to_string(),
                        ],
                        Some(dvi_path.clone()),
                        "DVI",
                        true,
                    ));
                    commands.push((
                        dvips_program.to_string_lossy().into_owned(),
                        vec!["-o".to_string(), ps_path.to_string(), dvi_path.to_string()],
                        Some(ps_path.clone()),
                        "PostScript",
                        false,
                    ));
                    commands.push((
                        ps2pdf_program.to_string_lossy().into_owned(),
                        vec![ps_path.to_string(), pdf_path.to_string()],
                        Some(pdf_path.clone()),
                        "PDF",
                        false,
                    ));
                }
            }
        }

        // Enable SyncTeX only for the managed preview commands. Custom drivers
        // can opt in by producing a sidecar alongside their PDF.
        if self.preview_artifacts && self.compiler_bin.is_none() {
            for (_, args, _, _, is_tex_engine) in &mut commands {
                if *is_tex_engine {
                    args.insert(0, "-synctex=1".to_string());
                } else if args.first().is_some_and(|arg| arg == "-X") {
                    args.insert(2, "--synctex".to_string());
                }
            }
        }
        copy_previous_external_aux_files(
            &request.build_root,
            previous_revision_limit,
            main_stem,
            &rev_dir,
        );

        trace.phase("external_command_setup");
        let mut diagnostics = Vec::new();
        for (program, args, expected_output_path, expected_output_kind, is_tex_engine) in commands {
            let pass_count = if is_tex_engine { 3 } else { 1 };
            for pass_index in 0..pass_count {
                trace.trace.external_processes += 1;
                execute_external_command(
                    &program,
                    &args,
                    &request.root,
                    &request.toplevel,
                    &mut diagnostics,
                    EXTERNAL_COMMAND_TIMEOUT,
                )
                .await?;

                if is_tex_engine && pass_index == 0 {
                    if let Some((bibliography_program, bibliography_args)) =
                        bibliography_command(&rev_dir, main_stem)
                    {
                        trace.trace.external_processes += 1;
                        execute_external_command(
                            &bibliography_program,
                            &bibliography_args,
                            &rev_dir,
                            &request.toplevel,
                            &mut diagnostics,
                            EXTERNAL_COMMAND_TIMEOUT,
                        )
                        .await?;
                    }
                }
            }

            if let Some(expected_output_path) = expected_output_path {
                if !expected_output_path.exists() {
                    return Err(CompileFailure {
                        diagnostics: vec![Diagnostic {
                            level: DiagnosticLevel::Error,
                            file: Some(request.toplevel.to_string()),
                            line: None,
                            message: format!(
                                "compiler `{program}` succeeded but did not produce expected {expected_output_kind} {}",
                                expected_output_path
                            ),
                        }],
                        message: format!(
                            "expected {expected_output_kind} {} was not created",
                            expected_output_path
                        ),
                    });
                }
            }
        }

        if !pdf_path.exists() {
            return Err(CompileFailure {
                diagnostics: vec![Diagnostic {
                    level: DiagnosticLevel::Error,
                    file: Some(request.toplevel.to_string()),
                    line: None,
                    message: format!(
                        "compiler succeeded but did not produce expected PDF {}",
                        pdf_path
                    ),
                }],
                message: format!("expected PDF {} was not created", pdf_path),
            });
        }

        let dep_trace = if depfile_path.exists() {
            let contents =
                fs::read_to_string(depfile_path.as_std_path()).map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to read depfile {}: {error}", depfile_path),
                    }],
                    message: format!("failed to read depfile {}: {error}", depfile_path),
                })?;
            parse_depfile(&request.root, &contents)
        } else if fls_path.exists() {
            let contents =
                fs::read_to_string(fls_path.as_std_path()).map_err(|error| CompileFailure {
                    diagnostics: vec![Diagnostic {
                        level: DiagnosticLevel::Error,
                        file: Some(request.toplevel.to_string()),
                        line: None,
                        message: format!("failed to read recorder file {}: {error}", fls_path),
                    }],
                    message: format!("failed to read recorder file {}: {error}", fls_path),
                })?;
            parse_fls(&request.root, &contents)
        } else {
            DepTrace::from_inputs([request.toplevel.clone()])
        };
        let dep_trace = if dep_trace
            .inputs
            .iter()
            .any(|path| path == &request.toplevel)
        {
            dep_trace
        } else {
            DepTrace::from_inputs(
                dep_trace
                    .inputs
                    .into_iter()
                    .chain([request.toplevel.clone()]),
            )
        };
        trace.phase("external_execution_and_dependency_trace");
        let output_size = fs::metadata(&pdf_path)
            .map(|metadata| metadata.len())
            .map_err(|error| CompileFailure {
                diagnostics: vec![Diagnostic {
                    level: DiagnosticLevel::Error,
                    file: Some(request.toplevel.to_string()),
                    line: None,
                    message: format!("failed to inspect external PDF: {error}"),
                }],
                message: format!("failed to inspect external PDF: {error}"),
            })?;
        if output_size > 256 * 1024 * 1024 {
            return Err(CompileFailure {
                diagnostics: vec![Diagnostic {
                    level: DiagnosticLevel::Error,
                    file: Some(request.toplevel.to_string()),
                    line: None,
                    message: "external PDF exceeds the 256 MiB output budget".into(),
                }],
                message: "external PDF exceeds the 256 MiB output budget".into(),
            });
        }
        let (renderer_page_metadata, page_artifacts) = match fs::read(&pdf_path)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| {
                crate::external_pages::extract_page_artifacts(
                    &bytes,
                    &request.build_root,
                    request.rev,
                    pdf_path
                        .file_name()
                        .context("missing original PDF filename")?,
                )
            }) {
            Ok(pages) => pages,
            Err(error) => {
                tracing::warn!(rev = request.rev, %error, "external PDF page adapter unavailable; keeping full-PDF passthrough");
                (Vec::new(), Vec::new())
            }
        };
        trace.phase("external_pdf_page_export");
        trace.trace.output_mode = if renderer_page_metadata.is_empty() {
            "pdf_passthrough"
        } else {
            "external_native_layout"
        }
        .into();
        trace.trace.output_pages = renderer_page_metadata.len();
        trace.trace.full_pdf_exports = 1;
        let build_meta_path = rev_dir.join("build-meta.json");
        let build_meta = BuildMeta {
            trace: trace.finish(),
            aux_sensitive: false,
            dirty_files: request.changed_files.clone(),
            start_checkpoint_id: None,
            start_page_index: 0,
            page_count: 0,
            execution_page_count: 0,
            rebuilt_page_count: 0,
            reused_page_count: 0,
            renderer_page_count: renderer_page_metadata.len(),
            renderer_rebuilt_page_count: renderer_page_metadata.len(),
            renderer_reused_page_count: 0,
            semantic_pass_count: 0,
            semantic_rerun_count: 0,
            semantic_fixpoint_reached: false,
            semantic_aux_backdated: false,
            checkpoint_writer_policy: SNAPSHOT_WRITE_POLICY.into(),
            checkpoint_attachment_counts: CheckpointAttachmentCounts::default(),
            checkpoint_suppression_counts: CheckpointSuppressionCounts::default(),
            checkpoint_write_outcome: CheckpointWriteOutcome::NotAttempted,
        };
        let serialized_build_meta =
            serde_json::to_vec_pretty(&build_meta).map_err(|error| CompileFailure {
                diagnostics: vec![Diagnostic {
                    level: DiagnosticLevel::Error,
                    file: Some(request.toplevel.to_string()),
                    line: None,
                    message: format!("failed to serialize build metadata: {error}"),
                }],
                message: format!("failed to serialize build metadata: {error}"),
            })?;
        fs::write(build_meta_path.as_std_path(), serialized_build_meta).map_err(|error| {
            CompileFailure {
                diagnostics: vec![Diagnostic {
                    level: DiagnosticLevel::Error,
                    file: Some(request.toplevel.to_string()),
                    line: None,
                    message: format!(
                        "failed to write build metadata {}: {error}",
                        build_meta_path
                    ),
                }],
                message: format!(
                    "failed to write build metadata {}: {error}",
                    build_meta_path
                ),
            }
        })?;

        Ok(CompileOutcome {
            pdf_path,
            diagnostics,
            dep_trace,
            page_artifacts,
            page_anchors: BTreeMap::new(),
            page_metadata: Vec::new(),
            renderer_page_metadata,
            reused_checkpoint_id: None,
            unchanged_tail: None,
            page_patches: Vec::new(),
        })
    }
}

/// Compiles with the engine thread in `slot`, which is started if necessary. With
/// `pages_first` the thread writes the file of the whole document after the answer.
async fn compile_with_engine(
    request: &CompileRequest,
    sources: &BTreeMap<Utf8PathBuf, String>,
    slot: &mut Option<EngineBackend>,
    stop: &Arc<AtomicBool>,
    pages_first: bool,
) -> Result<CompileOutcome, CompileFailure> {
    let mut trace = crate::compile_trace::TraceClock::new(engine_backend::NAME);
    let fail = |error: anyhow::Error| CompileFailure {
        diagnostics: vec![Diagnostic {
            level: DiagnosticLevel::Error,
            file: Some(request.toplevel.to_string()),
            line: None,
            message: format!("{error:#}"),
        }],
        message: format!("{error:#}"),
    };
    let job = engine_backend::Job {
        root: request.root.clone(),
        toplevel: request.toplevel.clone(),
        rev: request.rev,
        build_root: request.build_root.clone(),
        sources: sources.clone(),
        pages_first,
    };
    let engine = EngineBackend::for_document(slot, &request.toplevel, stop).map_err(fail)?;
    let result = engine.build(job, EXTERNAL_COMMAND_TIMEOUT).await;
    if result.is_err() {
        // The next build starts with a new engine.
        *slot = None;
    }
    let Some(build) = result.map_err(fail)? else {
        return Err(fail(anyhow::anyhow!("the build was stopped")));
    };
    trace.phase("engine");
    for (name, time) in &build.phases {
        let time = time.as_micros().min(u64::MAX.into()) as u64;
        *trace.trace.phases_us.entry((*name).into()).or_default() += time;
    }
    trace.trace.output_mode = "tex_compatible".into();
    trace.trace.output_pages = build.pages.len();
    trace.trace.reused_output_pages = build.reused_pages;
    trace.trace.semantic_passes = build.passes;
    trace.trace.session_prefix_restores = build.resumed_passes;
    trace.trace.kept_tail_pages = build.kept_pages;
    trace.trace.tail_mismatch = build.tail_mismatch.map(Into::into);
    trace.trace.external_processes = build.external_processes;
    trace.trace.full_pdf_exports = usize::from(!pages_first);
    let build_meta = BuildMeta {
        trace: trace.finish(),
        aux_sensitive: false,
        dirty_files: request.changed_files.clone(),
        start_checkpoint_id: None,
        start_page_index: build.resumed_pages,
        page_count: 0,
        execution_page_count: 0,
        rebuilt_page_count: 0,
        reused_page_count: 0,
        renderer_page_count: build.pages.len(),
        renderer_rebuilt_page_count: build.pages.len() - build.reused_pages,
        renderer_reused_page_count: build.reused_pages,
        semantic_pass_count: build.passes,
        semantic_rerun_count: build.passes.saturating_sub(1),
        semantic_fixpoint_reached: build.settled,
        semantic_aux_backdated: false,
        checkpoint_writer_policy: SNAPSHOT_WRITE_POLICY.into(),
        checkpoint_attachment_counts: CheckpointAttachmentCounts::default(),
        checkpoint_suppression_counts: CheckpointSuppressionCounts::default(),
        checkpoint_write_outcome: CheckpointWriteOutcome::NotAttempted,
    };
    let path = request
        .build_root
        .join(format!("rev-{}/build-meta.json", request.rev));
    serde_json::to_vec_pretty(&build_meta)
        .map_err(anyhow::Error::from)
        .and_then(|data| Ok(fs::write(&path, data)?))
        .map_err(fail)?;
    Ok(CompileOutcome {
        pdf_path: build.pdf_path,
        diagnostics: build.diagnostics,
        dep_trace: DepTrace::from_inputs(build.inputs),
        page_artifacts: build.artifacts,
        page_anchors: build.anchors,
        page_metadata: Vec::new(),
        renderer_page_metadata: build.pages,
        reused_checkpoint_id: None,
        unchanged_tail: None,
        page_patches: Vec::new(),
    })
}

async fn run_external_command(
    program: &str,
    args: &[String],
    current_dir: &Utf8Path,
    timeout: Duration,
) -> Result<Output, ExternalCommandError> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .current_dir(current_dir.as_std_path())
        .kill_on_drop(true);
    match tokio::time::timeout(timeout, command.output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(ExternalCommandError::Spawn(error)),
        Err(_) => Err(ExternalCommandError::Timeout),
    }
}

async fn execute_external_command(
    program: &str,
    args: &[String],
    current_dir: &Utf8Path,
    toplevel: &Utf8Path,
    diagnostics: &mut Vec<Diagnostic>,
    timeout: Duration,
) -> Result<Output, CompileFailure> {
    let output = run_external_command(program, args, current_dir, timeout)
        .await
        .map_err(|error| {
            let message = match error {
                ExternalCommandError::Spawn(error) => {
                    format!("failed to spawn compiler `{program}`: {error}")
                }
                ExternalCommandError::Timeout => format!(
                    "compiler `{program}` timed out after {} seconds",
                    timeout.as_secs_f32()
                ),
            };
            CompileFailure {
                diagnostics: vec![Diagnostic {
                    level: DiagnosticLevel::Error,
                    file: Some(toplevel.to_string()),
                    line: None,
                    message: message.clone(),
                }],
                message,
            }
        })?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let details = if stderr.trim().is_empty() {
            stdout.lines().rev().take(8).collect::<Vec<_>>().join("\n")
        } else {
            stderr.lines().rev().take(8).collect::<Vec<_>>().join("\n")
        };
        return Err(CompileFailure {
            diagnostics: vec![Diagnostic {
                level: DiagnosticLevel::Error,
                file: Some(toplevel.to_string()),
                line: None,
                message: if details.is_empty() {
                    format!("compiler `{program}` exited with status {}", output.status)
                } else {
                    details
                },
            }],
            message: format!("compiler `{program}` exited with status {}", output.status),
        });
    }

    for line in stderr.lines().chain(stdout.lines()) {
        let line = line.trim();
        if is_external_compiler_warning(line)
            && !diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message == line)
        {
            diagnostics.push(Diagnostic {
                level: DiagnosticLevel::Warning,
                file: Some(toplevel.to_string()),
                line: None,
                message: line.to_string(),
            });
        }
    }

    Ok(output)
}

fn is_external_compiler_warning(line: &str) -> bool {
    let lower = line.trim().to_ascii_lowercase();
    lower.starts_with("warning:")
        || lower.starts_with("latex warning:")
        || lower.starts_with("package ") && lower.contains(" warning:")
        || lower.starts_with("class ") && lower.contains(" warning:")
        || lower
            .split_once(" warning:")
            .is_some_and(|(producer, _)| !producer.is_empty() && !producer.contains(' '))
}

fn copy_previous_external_aux_files(
    build_root: &Utf8Path,
    current_rev: u64,
    main_stem: &str,
    rev_dir: &Utf8Path,
) {
    if current_rev <= 1 {
        return;
    }
    for suffix in ["aux", "toc", "out", "bbl", "bcf", "run.xml"] {
        let file_name = format!("{main_stem}.{suffix}");
        for rev in (1..current_rev).rev() {
            let source = build_root.join(format!("rev-{rev}/{file_name}"));
            if !source.exists() {
                continue;
            }
            let destination = rev_dir.join(&file_name);
            if let Err(error) = fs::copy(source.as_std_path(), destination.as_std_path()) {
                tracing::warn!("failed to seed external compiler aux file {source}: {error}");
            }
            break;
        }
    }
}

fn bibliography_command(rev_dir: &Utf8Path, main_stem: &str) -> Option<(String, Vec<String>)> {
    if rev_dir.join(format!("{main_stem}.bcf")).exists()
        && let Ok(program) = which::which("biber")
    {
        return Some((
            program.to_string_lossy().into_owned(),
            vec![main_stem.to_string()],
        ));
    }
    let aux_path = rev_dir.join(format!("{main_stem}.aux"));
    let needs_bibtex = fs::read_to_string(aux_path.as_std_path())
        .is_ok_and(|contents| contents.contains("\\bibdata"));
    if needs_bibtex && let Ok(program) = which::which("bibtex") {
        return Some((
            program.to_string_lossy().into_owned(),
            vec![main_stem.to_string()],
        ));
    }
    None
}

fn internal_diagnostics_failure(toplevel: &Utf8Path, build: ProjectPdfBuild) -> CompileFailure {
    CompileFailure {
        diagnostics: map_internal_diagnostics(toplevel, &build.run.diagnostics),
        message: "internal compiler reported diagnostics".to_string(),
    }
}

fn has_fatal_internal_diagnostics(diagnostics: &[VmDiagnostic]) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| !is_nonfatal_internal_diagnostic(diagnostic))
}

fn is_nonfatal_internal_diagnostic(diagnostic: &VmDiagnostic) -> bool {
    matches!(
        diagnostic.kind,
        VmDiagnosticKind::UndefinedControlSequence | VmDiagnosticKind::MissingFile
    ) || (diagnostic.kind == VmDiagnosticKind::ExplicitError
        && [
            "newcommand ",
            "renewcommand ",
            "newenvironment ",
            "renewenvironment ",
        ]
        .iter()
        .any(|prefix| diagnostic.detail.starts_with(prefix)))
}

fn map_internal_diagnostics(toplevel: &Utf8Path, diagnostics: &[VmDiagnostic]) -> Vec<Diagnostic> {
    let mut seen = BTreeSet::new();
    diagnostics
        .iter()
        .filter(|diagnostic| {
            let kind = match diagnostic.kind {
                VmDiagnosticKind::UndefinedControlSequence => 0,
                VmDiagnosticKind::MissingFile => 1,
                VmDiagnosticKind::ExplicitError => 2,
            };
            seen.insert((kind, diagnostic.detail.clone()))
        })
        .map(|diagnostic| Diagnostic {
            level: if is_nonfatal_internal_diagnostic(diagnostic) {
                DiagnosticLevel::Warning
            } else {
                DiagnosticLevel::Error
            },
            file: Some(toplevel.to_string()),
            line: None,
            message: diagnostic.detail.clone(),
        })
        .collect()
}

fn load_latest_previous_internal_build(
    build_root: &Utf8Path,
    current_rev: u64,
) -> anyhow::Result<Option<PreviousInternalBuild>> {
    if current_rev <= 1 {
        return Ok(None);
    }

    for previous_rev in (1..current_rev).rev() {
        let rev_dir = build_root.join(format!("rev-{previous_rev}"));
        if is_live_preview_revision(build_root, previous_rev) {
            return Ok(None);
        }
        let checkpoint_path = rev_dir.join("checkpoints.json");
        let page_metadata_path = rev_dir.join("page-metadata.json");
        let execution_page_metadata_path = rev_dir.join("execution-page-metadata.json");
        let output_path = rev_dir.join("output.txt");
        let sources_path = rev_dir.join("sources.json");
        let aux_path = rev_dir.join("aux.json");
        let concrete_aux_path = rev_dir.join("semantic.aux");
        if !checkpoint_path.exists()
            || !page_metadata_path.exists()
            || !output_path.exists()
            || !sources_path.exists()
        {
            continue;
        }
        let CheckpointBundleReuse::Hit(bundle) = load_checkpoint_bundle_for_reuse(&checkpoint_path)
        else {
            continue;
        };
        let checkpoint_page_metadata_path = if execution_page_metadata_path.exists() {
            &execution_page_metadata_path
        } else {
            &page_metadata_path
        };
        let page_metadata = load_page_artifact_metadata(checkpoint_page_metadata_path)?;
        let output = fs::read_to_string(output_path.as_std_path())
            .with_context(|| format!("failed to read {output_path}"))?;
        let sources = serde_json::from_slice::<StoredSourceTexts>(
            &fs::read(sources_path.as_std_path())
                .with_context(|| format!("failed to read {sources_path}"))?,
        )
        .with_context(|| format!("failed to parse {sources_path}"))?;
        let semantic_aux_payload = if aux_path.exists() {
            Some(
                fs::read(aux_path.as_std_path())
                    .with_context(|| format!("failed to read {aux_path}"))?,
            )
        } else {
            None
        };
        let semantic_aux_concrete_payload = if concrete_aux_path.exists() {
            Some(
                fs::read(concrete_aux_path.as_std_path())
                    .with_context(|| format!("failed to read {concrete_aux_path}"))?,
            )
        } else {
            None
        };
        let raw_sources = sources.files;
        let executed_sources = if sources.executed_files.is_empty() {
            raw_sources.clone()
        } else {
            sources.executed_files
        };
        return Ok(Some(PreviousInternalBuild {
            rev: previous_rev,
            bundle,
            page_metadata,
            output,
            sources: raw_sources,
            executed_sources,
            rewrite_spans: sources.rewrite_spans,
            module_traces: sources.module_traces,
            module_checkpoints: sources.module_checkpoints,
            semantic_aux: if let Some(payload) = semantic_aux_payload.as_deref() {
                Some(
                    serde_json::from_slice::<SemanticAux>(payload)
                        .with_context(|| format!("failed to parse {aux_path}"))?,
                )
            } else if let Some(payload) = semantic_aux_concrete_payload.as_deref() {
                Some(
                    parse_concrete_semantic_aux(payload)
                        .with_context(|| format!("failed to parse {concrete_aux_path}"))?,
                )
            } else {
                None
            },
            semantic_aux_payload,
            semantic_aux_concrete_payload,
        }));
    }

    Ok(None)
}

fn load_page_artifact_metadata(path: &Utf8Path) -> anyhow::Result<Vec<PageArtifactMeta>> {
    serde_json::from_slice::<Vec<PageArtifactMeta>>(
        &fs::read(path.as_std_path()).with_context(|| format!("failed to read {path}"))?,
    )
    .with_context(|| format!("failed to parse {path}"))
}

/// Output reuse needs the applied page manifest, never a VM checkpoint or a
/// successful-but-unpublished revision discovered by directory order.
async fn load_preview_output_baseline(
    build_root: &Utf8Path,
    current_rev: u64,
    applied_rev: Option<u64>,
) -> Option<(u64, Vec<PageArtifactMeta>)> {
    let published = crate::preview_persistence::published_page_metadata(build_root)
        .await
        .ok()
        .flatten();
    let target_rev = applied_rev.or_else(|| published.as_ref().map(|(rev, _)| *rev))?;
    if target_rev == 0 || target_rev >= current_rev {
        return None;
    }
    if let Some((rev, pages)) = published {
        if rev == target_rev {
            return Some((rev, pages));
        }
    }
    // Direct driver callers can supply the applied revision without a daemon
    // manifest. A missing/corrupt cache means re-exporting current pages.
    load_page_artifact_metadata(&build_root.join(format!("rev-{target_rev}/page-metadata.json")))
        .ok()
        .map(|pages| (target_rev, pages))
}

fn save_source_texts(
    path: &Utf8Path,
    root: &Utf8Path,
    inputs: &[Utf8PathBuf],
    executed_files: &BTreeMap<Utf8PathBuf, String>,
    rewrite_spans: &BTreeMap<Utf8PathBuf, Vec<MaterializedRewriteSpan>>,
    module_traces: &[StoredModuleTrace],
    module_checkpoints: &[StoredModuleCheckpoint],
) -> anyhow::Result<()> {
    let mut files = BTreeMap::new();
    for input in inputs {
        let full_path = root.join(input);
        if !full_path.exists() {
            continue;
        }
        if let Ok(contents) = read_tex_source_lossy(&full_path) {
            files.insert(input.clone(), contents);
        }
    }
    let payload = serde_json::to_vec_pretty(&StoredSourceTexts {
        files,
        executed_files: executed_files.clone(),
        rewrite_spans: rewrite_spans.clone(),
        module_traces: module_traces.to_vec(),
        module_checkpoints: module_checkpoints.to_vec(),
    })
    .context("failed to serialize source text snapshot")?;
    fs::write(path.as_std_path(), payload).with_context(|| format!("failed to write {path}"))?;
    Ok(())
}

fn replay_checkpoint_from_stored(
    checkpoint: &StoredCheckpoint,
    toplevel: &Utf8Path,
) -> Option<ProjectReplayCheckpoint> {
    if !checkpoint_is_replay_safe(checkpoint) {
        return None;
    }
    checkpoint
        .snapshot_for_restore()
        .map(|restore| ProjectReplayCheckpoint {
            output_offset_utf8: checkpoint.meta.output_start_utf8,
            snapshot: restore.state().clone(),
            resume_path: checkpoint
                .meta
                .resume_path
                .clone()
                .unwrap_or_else(|| toplevel.to_path_buf()),
            source_offset_utf8: checkpoint.meta.source_offset_utf8,
            continuation_stack: checkpoint.meta.continuation_stack.clone(),
            render_event_prefix: Default::default(),
        })
}

fn select_shipout_replay_plan(
    previous: &PreviousInternalBuild,
    root: &Utf8Path,
    toplevel: &Utf8Path,
    changed_files: &[Utf8PathBuf],
    current_source_overrides: Option<&BTreeMap<Utf8PathBuf, String>>,
) -> anyhow::Result<Option<ShipoutReplayPlan>> {
    select_shipout_replay_plan_with_spans(
        previous,
        root,
        toplevel,
        changed_files,
        current_source_overrides,
        None,
        None,
    )
}

fn select_shipout_replay_plan_with_spans(
    previous: &PreviousInternalBuild,
    root: &Utf8Path,
    toplevel: &Utf8Path,
    changed_files: &[Utf8PathBuf],
    current_source_overrides: Option<&BTreeMap<Utf8PathBuf, String>>,
    current_rewrite_spans: Option<&BTreeMap<Utf8PathBuf, Vec<MaterializedRewriteSpan>>>,
    force_conservative_files: Option<&[Utf8PathBuf]>,
) -> anyhow::Result<Option<ShipoutReplayPlan>> {
    let cp0_plan = || -> anyhow::Result<ShipoutReplayPlan> {
        let stored_checkpoint = previous
            .bundle
            .checkpoints
            .first()
            .context("missing preamble checkpoint")?;
        Ok(ShipoutReplayPlan {
            checkpoint: replay_checkpoint_from_stored(stored_checkpoint, toplevel)
                .context("preamble checkpoint is unsafe for continuation replay")?,
            checkpoint_id: stored_checkpoint.meta.checkpoint_id.clone(),
            start_page_index: 0,
            output_prefix: previous
                .output
                .get(..stored_checkpoint.meta.output_start_utf8 as usize)
                .context("preamble output cursor is outside the saved output")?
                .to_string(),
            specificity_rank: 0,
            fallback_reason: None,
        })
    };
    let mut best_plan: Option<ShipoutReplayPlan> = None;
    let mut replay_dirty_files = changed_files.to_vec();
    if let Some(source_overrides) = current_source_overrides {
        for (path, current_contents) in source_overrides {
            if changed_files.contains(path) {
                continue;
            }
            if previous
                .executed_sources
                .get(path)
                .is_some_and(|previous_contents| previous_contents == current_contents)
            {
                continue;
            }
            replay_dirty_files.push(path.clone());
        }
    }
    for changed_file in &replay_dirty_files {
        let force_conservative_replay = force_conservative_files
            .is_some_and(|files| files.iter().any(|forced_file| forced_file == changed_file));
        let checkpoint_start_page_index = |checkpoint: &StoredCheckpoint| {
            if checkpoint.meta.kind == CheckpointKind::InputBoundary {
                previous
                    .page_metadata
                    .last()
                    .map(|page| checkpoint.meta.page_index_after.min(page.index))
                    .unwrap_or_default()
            } else {
                previous
                    .page_metadata
                    .iter()
                    .find(|page| page.text_end_utf8 > checkpoint.meta.output_start_utf8)
                    .map(|page| page.index)
                    .or_else(|| previous.page_metadata.last().map(|page| page.index))
                    .unwrap_or_default()
            }
        };
        let current_path = root.join(changed_file);
        if !current_path.exists()
            && current_source_overrides.is_none_or(|sources| !sources.contains_key(changed_file))
        {
            let candidate_plan = if changed_file.as_path() == toplevel {
                Some(cp0_plan()?)
            } else {
                previous
                    .bundle
                    .checkpoints
                    .iter()
                    .filter(|checkpoint| {
                        checkpoint.meta.kind == CheckpointKind::InputBoundary
                            && checkpoint.meta.input_boundary_kind
                                == Some(VmModuleCheckpointKind::Enter)
                            && checkpoint.meta.module_path.as_ref() == Some(changed_file)
                    })
                    .min_by_key(|checkpoint| checkpoint.meta.output_start_utf8)
                    .and_then(|checkpoint| {
                        replay_checkpoint_from_stored(checkpoint, toplevel).map(
                            |replay_checkpoint| {
                                let start_page_index = checkpoint_start_page_index(checkpoint);
                                let output_prefix_end = (checkpoint.meta.output_start_utf8
                                    as usize)
                                    .min(previous.output.len());
                                ShipoutReplayPlan {
                                    checkpoint: replay_checkpoint,
                                    checkpoint_id: checkpoint.meta.checkpoint_id.clone(),
                                    start_page_index,
                                    output_prefix: previous.output[..output_prefix_end].to_string(),
                                    specificity_rank: 2,
                                    fallback_reason: None,
                                }
                            },
                        )
                    })
                    .or_else(|| cp0_plan().ok())
            };
            best_plan = match (best_plan, candidate_plan) {
                (Some(existing), Some(candidate))
                    if existing.start_page_index < candidate.start_page_index
                        || (existing.start_page_index == candidate.start_page_index
                            && (existing.output_prefix.len() < candidate.output_prefix.len()
                                || (existing.output_prefix.len()
                                    == candidate.output_prefix.len()
                                    && existing.specificity_rank
                                        >= candidate.specificity_rank))) =>
                {
                    Some(existing)
                }
                (_, plan) => plan,
            };
            continue;
        }
        let semantic_override_changed = current_source_overrides
            .and_then(|sources| sources.get(changed_file))
            .is_some_and(|current_contents| {
                previous
                    .executed_sources
                    .get(changed_file)
                    .is_none_or(|previous_contents| previous_contents != current_contents)
            });
        let override_only_dirty =
            !changed_files.contains(changed_file) && semantic_override_changed;
        let semantic_override_rewrite_changed = semantic_override_changed
            && current_rewrite_spans
                .and_then(|spans| spans.get(changed_file))
                .and_then(|current_spans| {
                    previous
                        .rewrite_spans
                        .get(changed_file)
                        .and_then(|previous_spans| {
                            earliest_changed_rewrite_span_offset(previous_spans, current_spans)
                        })
                })
                .is_some();
        if force_conservative_replay || semantic_override_rewrite_changed {
            let candidate_plan = if changed_file.as_path() == toplevel {
                Some(cp0_plan()?)
            } else {
                previous
                    .bundle
                    .checkpoints
                    .iter()
                    .filter(|checkpoint| {
                        checkpoint.meta.kind == CheckpointKind::InputBoundary
                            && checkpoint.meta.input_boundary_kind
                                == Some(VmModuleCheckpointKind::Enter)
                            && checkpoint.meta.module_path.as_ref() == Some(changed_file)
                    })
                    .min_by_key(|checkpoint| checkpoint.meta.output_start_utf8)
                    .and_then(|checkpoint| {
                        replay_checkpoint_from_stored(checkpoint, toplevel).map(
                            |replay_checkpoint| {
                                let start_page_index = checkpoint_start_page_index(checkpoint);
                                let output_prefix_end = (checkpoint.meta.output_start_utf8
                                    as usize)
                                    .min(previous.output.len());
                                ShipoutReplayPlan {
                                    checkpoint: replay_checkpoint,
                                    checkpoint_id: checkpoint.meta.checkpoint_id.clone(),
                                    start_page_index,
                                    output_prefix: previous.output[..output_prefix_end].to_string(),
                                    specificity_rank: 2,
                                    fallback_reason: None,
                                }
                            },
                        )
                    })
                    .or_else(|| cp0_plan().ok())
            };
            best_plan = match (best_plan, candidate_plan) {
                (Some(existing), Some(candidate))
                    if existing.start_page_index < candidate.start_page_index
                        || (existing.start_page_index == candidate.start_page_index
                            && (existing.output_prefix.len() < candidate.output_prefix.len()
                                || (existing.output_prefix.len()
                                    == candidate.output_prefix.len()
                                    && existing.specificity_rank
                                        >= candidate.specificity_rank))) =>
                {
                    Some(existing)
                }
                (_, plan) => plan,
            };
            continue;
        }
        let semantic_override_diff_offset = if override_only_dirty {
            current_rewrite_spans
                .and_then(|spans| spans.get(changed_file))
                .and_then(|current_spans| {
                    previous
                        .rewrite_spans
                        .get(changed_file)
                        .and_then(|previous_spans| {
                            earliest_changed_rewrite_span_offset(previous_spans, current_spans)
                        })
                })
        } else {
            None
        };
        let semantic_override_checkpoint_source_offset = if override_only_dirty {
            current_rewrite_spans
                .and_then(|spans| spans.get(changed_file))
                .and_then(|current_spans| {
                    previous
                        .rewrite_spans
                        .get(changed_file)
                        .and_then(|previous_spans| {
                            earliest_changed_rewrite_span_source_offset(
                                previous_spans,
                                current_spans,
                            )
                        })
                })
        } else {
            None
        };
        if override_only_dirty {
            if semantic_override_diff_offset.is_some() {
                // Fall through into the regular file-local replay selector with a semantic offset.
            } else {
                let candidate_plan = if changed_file.as_path() == toplevel {
                    Some(cp0_plan()?)
                } else {
                    previous
                        .bundle
                        .checkpoints
                        .iter()
                        .filter(|checkpoint| {
                            checkpoint.meta.kind == CheckpointKind::InputBoundary
                                && checkpoint.meta.input_boundary_kind
                                    == Some(VmModuleCheckpointKind::Enter)
                                && checkpoint.meta.module_path.as_ref() == Some(changed_file)
                        })
                        .min_by_key(|checkpoint| checkpoint.meta.output_start_utf8)
                        .and_then(|checkpoint| {
                            replay_checkpoint_from_stored(checkpoint, toplevel).map(
                                |replay_checkpoint| {
                                    let start_page_index = checkpoint_start_page_index(checkpoint);
                                    let output_prefix_end = (checkpoint.meta.output_start_utf8
                                        as usize)
                                        .min(previous.output.len());
                                    ShipoutReplayPlan {
                                        checkpoint: replay_checkpoint,
                                        checkpoint_id: checkpoint.meta.checkpoint_id.clone(),
                                        start_page_index,
                                        output_prefix: previous.output[..output_prefix_end]
                                            .to_string(),
                                        specificity_rank: 2,
                                        fallback_reason: None,
                                    }
                                },
                            )
                        })
                        .or_else(|| cp0_plan().ok())
                };
                best_plan = match (best_plan, candidate_plan) {
                    (Some(existing), Some(candidate))
                        if existing.start_page_index < candidate.start_page_index
                            || (existing.start_page_index == candidate.start_page_index
                                && (existing.output_prefix.len()
                                    < candidate.output_prefix.len()
                                    || (existing.output_prefix.len()
                                        == candidate.output_prefix.len()
                                        && existing.specificity_rank
                                            >= candidate.specificity_rank))) =>
                    {
                        Some(existing)
                    }
                    (_, plan) => plan,
                };
                continue;
            }
        }
        let current_contents = match read_tex_source_lossy(&current_path) {
            Ok(contents) => contents,
            Err(_) => return Ok(None),
        };
        let diff_offset = semantic_override_diff_offset
            .map(|offset| offset as usize)
            .unwrap_or_else(|| {
                previous
                    .sources
                    .get(changed_file)
                    .map_or(0, |previous_contents| {
                        earliest_changed_offset(previous_contents, &current_contents)
                    })
            });
        let checkpoint_diff_offset = semantic_override_checkpoint_source_offset
            .map(|offset| offset as usize)
            .unwrap_or(diff_offset);

        let mut span_page_index = None;
        let mut last_page_index = None;
        for page in &previous.page_metadata {
            for span in &page.source_spans {
                if span.file != *changed_file {
                    continue;
                }
                last_page_index = Some(page.index);
                if (diff_offset as u32) < span.end_utf8 {
                    span_page_index = Some(page.index);
                    break;
                }
            }
            if span_page_index.is_some() {
                break;
            }
        }
        let span_page_index = span_page_index.or(last_page_index);
        let candidate_plan = if changed_file.as_path() == toplevel {
            let mut shipout_candidate = None;
            let file_page_index = {
                let offset_page_index = previous
                    .bundle
                    .checkpoints
                    .iter()
                    .filter(|checkpoint| checkpoint.meta.page_index_after > 0)
                    .take_while(|checkpoint| {
                        checkpoint.meta.source_offset_utf8 <= checkpoint_diff_offset as u32
                    })
                    .last()
                    .map(|checkpoint| checkpoint.meta.page_index_after);
                offset_page_index.or(span_page_index)
            };
            if let Some(file_page_index) = file_page_index {
                if file_page_index > 0 {
                    let checkpoint = previous
                        .bundle
                        .checkpoints
                        .iter()
                        .find(|checkpoint| checkpoint.meta.page_index_after == file_page_index)
                        .and_then(|checkpoint| {
                            replay_checkpoint_from_stored(checkpoint, toplevel).map(
                                |replay_checkpoint| {
                                    (checkpoint.meta.checkpoint_id.clone(), replay_checkpoint)
                                },
                            )
                        });
                    if let Some((checkpoint_id, checkpoint)) = checkpoint {
                        let prefix_output_end = previous
                            .page_metadata
                            .get(file_page_index)
                            .map(|page| page.text_start_utf8 as usize)
                            .unwrap_or(previous.output.len())
                            .min(previous.output.len());
                        shipout_candidate = Some(ShipoutReplayPlan {
                            checkpoint,
                            checkpoint_id,
                            start_page_index: file_page_index,
                            output_prefix: previous.output[..prefix_output_end].to_string(),
                            specificity_rank: 1,
                            fallback_reason: None,
                        });
                    }
                }
            }
            let input_boundary_candidate = previous
                .bundle
                .checkpoints
                .iter()
                .filter(|checkpoint| {
                    checkpoint.meta.kind == CheckpointKind::InputBoundary
                        && checkpoint.meta.resume_path.as_ref() == Some(changed_file)
                        && checkpoint.meta.source_offset_utf8 <= checkpoint_diff_offset as u32
                        && semantic_override_diff_offset
                            .is_none_or(|limit| checkpoint.meta.output_start_utf8 <= limit)
                })
                .max_by_key(|checkpoint| {
                    (
                        checkpoint.meta.source_offset_utf8,
                        checkpoint.meta.output_start_utf8,
                    )
                })
                .and_then(|checkpoint| {
                    replay_checkpoint_from_stored(checkpoint, toplevel).map(|replay_checkpoint| {
                        let start_page_index = checkpoint_start_page_index(checkpoint);
                        let output_prefix_end =
                            (checkpoint.meta.output_start_utf8 as usize).min(previous.output.len());
                        ShipoutReplayPlan {
                            checkpoint: replay_checkpoint,
                            checkpoint_id: checkpoint.meta.checkpoint_id.clone(),
                            start_page_index,
                            output_prefix: previous.output[..output_prefix_end].to_string(),
                            specificity_rank: 2,
                            fallback_reason: None,
                        }
                    })
                });
            match (shipout_candidate, input_boundary_candidate) {
                (Some(shipout), Some(input_boundary))
                    if shipout.start_page_index > input_boundary.start_page_index
                        || (shipout.start_page_index == input_boundary.start_page_index
                            && (shipout.output_prefix.len()
                                > input_boundary.output_prefix.len()
                                || (shipout.output_prefix.len()
                                    == input_boundary.output_prefix.len()
                                    && shipout.specificity_rank
                                        > input_boundary.specificity_rank))) =>
                {
                    Some(shipout)
                }
                (Some(_), Some(input_boundary)) => Some(input_boundary),
                (Some(shipout), None) => Some(shipout),
                (None, Some(input_boundary)) => Some(input_boundary),
                (None, None) => Some(cp0_plan()?),
            }
        } else {
            let mut selected_internal_checkpoints: Vec<&StoredCheckpoint> = Vec::new();
            for checkpoint in previous.bundle.checkpoints.iter().filter(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.resume_path.as_ref() == Some(changed_file)
                    && checkpoint.meta.source_offset_utf8 <= checkpoint_diff_offset as u32
                    && semantic_override_diff_offset
                        .is_none_or(|limit| checkpoint.meta.output_start_utf8 <= limit)
            }) {
                if let Some(existing_index) =
                    selected_internal_checkpoints.iter().position(|existing| {
                        existing.meta.continuation_stack == checkpoint.meta.continuation_stack
                    })
                {
                    let existing = selected_internal_checkpoints[existing_index];
                    if existing.meta.source_offset_utf8 < checkpoint.meta.source_offset_utf8
                        || (existing.meta.source_offset_utf8 == checkpoint.meta.source_offset_utf8
                            && existing.meta.output_start_utf8 < checkpoint.meta.output_start_utf8)
                    {
                        selected_internal_checkpoints[existing_index] = checkpoint;
                    }
                    continue;
                }
                selected_internal_checkpoints.push(checkpoint);
            }
            let selected_internal_checkpoint = if selected_internal_checkpoints.len() > 1 {
                selected_internal_checkpoints
                    .into_iter()
                    .min_by_key(|checkpoint| checkpoint.meta.output_start_utf8)
            } else {
                selected_internal_checkpoints.into_iter().next()
            };
            let mut candidate_plan = selected_internal_checkpoint.and_then(|checkpoint| {
                replay_checkpoint_from_stored(checkpoint, toplevel).map(|replay_checkpoint| {
                    let start_page_index = checkpoint_start_page_index(checkpoint);
                    let output_prefix_end =
                        (checkpoint.meta.output_start_utf8 as usize).min(previous.output.len());
                    ShipoutReplayPlan {
                        checkpoint: replay_checkpoint,
                        checkpoint_id: checkpoint.meta.checkpoint_id.clone(),
                        start_page_index,
                        output_prefix: previous.output[..output_prefix_end].to_string(),
                        specificity_rank: 2,
                        fallback_reason: None,
                    }
                })
            });
            if candidate_plan.is_none() {
                candidate_plan = previous
                    .bundle
                    .checkpoints
                    .iter()
                    .filter(|checkpoint| {
                        checkpoint.meta.kind == CheckpointKind::InputBoundary
                            && checkpoint.meta.input_boundary_kind
                                == Some(VmModuleCheckpointKind::Enter)
                            && checkpoint.meta.module_path.as_ref() == Some(changed_file)
                            && semantic_override_diff_offset
                                .is_none_or(|limit| checkpoint.meta.output_start_utf8 <= limit)
                    })
                    .min_by_key(|checkpoint| checkpoint.meta.output_start_utf8)
                    .and_then(|checkpoint| {
                        replay_checkpoint_from_stored(checkpoint, toplevel).map(
                            |replay_checkpoint| {
                                let start_page_index = checkpoint_start_page_index(checkpoint);
                                let output_prefix_end = (checkpoint.meta.output_start_utf8
                                    as usize)
                                    .min(previous.output.len());
                                ShipoutReplayPlan {
                                    checkpoint: replay_checkpoint,
                                    checkpoint_id: checkpoint.meta.checkpoint_id.clone(),
                                    start_page_index,
                                    output_prefix: previous.output[..output_prefix_end].to_string(),
                                    specificity_rank: 2,
                                    fallback_reason: None,
                                }
                            },
                        )
                    });
            }
            if candidate_plan.is_none() {
                let trace_page_index =
                    previous
                        .sources
                        .get(changed_file)
                        .and_then(|previous_source| {
                            previous
                                .module_traces
                                .iter()
                                .filter(|trace| trace.path == *changed_file)
                                .map(|trace| {
                                    let trace_source_start =
                                        trace.source_start_utf8.min(previous_source.len() as u32);
                                    let trace_source_end =
                                        if trace.source_end_utf8 > trace_source_start {
                                            trace.source_end_utf8.min(previous_source.len() as u32)
                                        } else {
                                            previous_source.len() as u32
                                        };
                                    if (diff_offset as u32) < trace_source_start
                                        || (diff_offset as u32) > trace_source_end
                                    {
                                        return None;
                                    }
                                    let trace_output_len = trace
                                        .output_end_utf8
                                        .saturating_sub(trace.output_start_utf8)
                                        .max(1);
                                    let trace_source_len =
                                        trace_source_end.saturating_sub(trace_source_start).max(1);
                                    let target_output_utf8 = if (diff_offset as u32)
                                        >= trace_source_end
                                    {
                                        trace.output_end_utf8
                                    } else {
                                        trace.output_start_utf8
                                            + ((((diff_offset as u32) - trace_source_start) as u64
                                                * trace_output_len as u64)
                                                / trace_source_len as u64)
                                                as u32
                                    };
                                    previous
                                        .page_metadata
                                        .iter()
                                        .find(|page| page.text_end_utf8 > target_output_utf8)
                                        .map(|page| page.index)
                                        .or_else(|| {
                                            previous.page_metadata.last().map(|page| page.index)
                                        })
                                })
                                .min()
                                .flatten()
                        });
                let file_page_index = trace_page_index.or(span_page_index);
                if let Some(file_page_index) = file_page_index.filter(|index| *index > 0) {
                    let checkpoint = previous
                        .bundle
                        .checkpoints
                        .iter()
                        .find(|checkpoint| checkpoint.meta.page_index_after == file_page_index)
                        .and_then(|checkpoint| {
                            replay_checkpoint_from_stored(checkpoint, toplevel).map(
                                |replay_checkpoint| {
                                    (checkpoint.meta.checkpoint_id.clone(), replay_checkpoint)
                                },
                            )
                        });
                    if let Some((checkpoint_id, checkpoint)) = checkpoint {
                        let prefix_output_end = previous
                            .page_metadata
                            .get(file_page_index)
                            .map(|page| page.text_start_utf8 as usize)
                            .unwrap_or(previous.output.len())
                            .min(previous.output.len());
                        candidate_plan = Some(ShipoutReplayPlan {
                            checkpoint,
                            checkpoint_id,
                            start_page_index: file_page_index,
                            output_prefix: previous.output[..prefix_output_end].to_string(),
                            specificity_rank: 1,
                            fallback_reason: None,
                        });
                    }
                }
            }
            candidate_plan
        };
        best_plan = match (best_plan, candidate_plan) {
            (Some(existing), Some(candidate))
                if existing.start_page_index < candidate.start_page_index
                    || (existing.start_page_index == candidate.start_page_index
                        && (existing.output_prefix.len() < candidate.output_prefix.len()
                            || (existing.output_prefix.len()
                                == candidate.output_prefix.len()
                                && existing.specificity_rank >= candidate.specificity_rank))) =>
            {
                Some(existing)
            }
            (_, plan) => plan,
        };
    }

    // Execution offsets do not describe the scanner's lookahead readset. An
    // active parent source may already own recovery events for its whole suffix.
    // Until those effects have an execution-owned invalidation contract, start
    // at the safe preamble when any such input bytes changed.
    if let Some(plan) = &best_plan {
        if let (Some(continuation), Some(capture)) = (
            plan.checkpoint.snapshot.input_continuation.as_ref(),
            plan.checkpoint.snapshot.semantic_capture.as_ref(),
        ) {
            for path in &replay_dirty_files {
                if !capture.source_buffers.contains_key(path)
                    || !continuation
                        .source_stack
                        .iter()
                        .any(|frame| frame.path == *path)
                {
                    continue;
                }
                let override_source =
                    current_source_overrides.and_then(|sources| sources.get(path));
                let current = override_source
                    .cloned()
                    .or_else(|| read_tex_source_lossy(&root.join(path)).ok());
                let previous_source = if override_source.is_some() {
                    previous.executed_sources.get(path)
                } else {
                    previous.sources.get(path)
                };
                if previous_source
                    .zip(current.as_ref())
                    .is_some_and(|(old, new)| old == new)
                {
                    continue;
                }
                let mut fallback = cp0_plan()?;
                fallback.fallback_reason = Some("changed_active_source_scanner_lookahead");
                best_plan = Some(fallback);
                break;
            }
        }
    }
    Ok(best_plan)
}

fn earliest_changed_rewrite_span_offsets(
    previous_spans: &[MaterializedRewriteSpan],
    current_spans: &[MaterializedRewriteSpan],
) -> Option<(u32, u32)> {
    let mut span_keys = previous_spans
        .iter()
        .map(|span| (span.start_utf8, span.end_utf8))
        .collect::<BTreeSet<_>>();
    span_keys.extend(
        current_spans
            .iter()
            .map(|span| (span.start_utf8, span.end_utf8)),
    );
    for (start_utf8, end_utf8) in span_keys {
        let previous_span = previous_spans
            .iter()
            .find(|span| span.start_utf8 == start_utf8 && span.end_utf8 == end_utf8);
        let current_span = current_spans
            .iter()
            .find(|span| span.start_utf8 == start_utf8 && span.end_utf8 == end_utf8);
        let previous_rendered = previous_span.map(|span| span.rendered.as_str());
        let current_rendered = current_span.map(|span| span.rendered.as_str());
        if previous_rendered != current_rendered {
            return Some((
                start_utf8,
                previous_span
                    .map(|span| span.output_start_utf8)
                    .unwrap_or(start_utf8),
            ));
        }
    }
    None
}

fn earliest_changed_rewrite_span_offset(
    previous_spans: &[MaterializedRewriteSpan],
    current_spans: &[MaterializedRewriteSpan],
) -> Option<u32> {
    earliest_changed_rewrite_span_offsets(previous_spans, current_spans)
        .map(|(start_utf8, _)| start_utf8)
}

fn earliest_changed_rewrite_span_source_offset(
    previous_spans: &[MaterializedRewriteSpan],
    current_spans: &[MaterializedRewriteSpan],
) -> Option<u32> {
    earliest_changed_rewrite_span_offsets(previous_spans, current_spans)
        .map(|(_, output_start_utf8)| output_start_utf8)
}

fn earliest_changed_offset(previous: &str, current: &str) -> usize {
    let shared_prefix = previous
        .bytes()
        .zip(current.bytes())
        .take_while(|(left, right)| left == right)
        .count();
    shared_prefix.min(previous.len()).min(current.len())
}

fn shift_shipout_source_offset(
    previous_toplevel_source: Option<&str>,
    current_toplevel_source: &str,
    previous_source_offset_utf8: u32,
    current_page_floor_utf8: u32,
) -> u32 {
    let mut shifted = previous_source_offset_utf8 as usize;
    if let Some(previous_source) = previous_toplevel_source {
        let shared_prefix = earliest_changed_offset(previous_source, current_toplevel_source);
        let previous_suffix = &previous_source.as_bytes()[shared_prefix..];
        let current_suffix = &current_toplevel_source.as_bytes()[shared_prefix..];
        let shared_suffix = previous_suffix
            .iter()
            .rev()
            .zip(current_suffix.iter().rev())
            .take_while(|(left, right)| left == right)
            .count();
        let previous_change_end = previous_source.len().saturating_sub(shared_suffix);
        let current_change_end = current_toplevel_source.len().saturating_sub(shared_suffix);
        if shifted <= shared_prefix {
            shifted = shifted.min(current_toplevel_source.len());
        } else if shifted >= previous_change_end {
            shifted = current_change_end
                .saturating_add(shifted.saturating_sub(previous_change_end))
                .min(current_toplevel_source.len());
        } else {
            shifted = shared_prefix
                .saturating_add(
                    shifted
                        .saturating_sub(shared_prefix)
                        .min(current_change_end.saturating_sub(shared_prefix)),
                )
                .min(current_toplevel_source.len());
        }
    } else {
        shifted = shifted.min(current_toplevel_source.len());
    }
    shifted = shifted
        .max(current_page_floor_utf8 as usize)
        .min(current_toplevel_source.len());
    while shifted < current_toplevel_source.len()
        && !current_toplevel_source.is_char_boundary(shifted)
    {
        shifted += 1;
    }
    shifted as u32
}

fn rebase_reused_shipout_checkpoint(
    previous_sources: &BTreeMap<Utf8PathBuf, String>,
    previous_module_traces: &[StoredModuleTrace],
    previous_module_checkpoints: &[StoredModuleCheckpoint],
    current_sources: &BTreeMap<Utf8PathBuf, String>,
    previous_page_metadata: &[PageArtifactMeta],
    previous_page_index: usize,
    page_metadata: &[ProjectPageMeta],
    current_page_index: usize,
    checkpoint: &mut ProjectReplayCheckpoint,
) {
    let rebase_with_bounds = |current_source: &str,
                              previous_source: Option<&str>,
                              source_offset_utf8: u32,
                              bounds: Option<(u32, u32, u32)>| {
        if let Some((previous_floor, current_floor, current_ceiling)) = bounds {
            let mut rebased = (current_floor as usize)
                .saturating_add(source_offset_utf8.saturating_sub(previous_floor) as usize)
                .min(current_source.len())
                .min(current_ceiling as usize);
            while rebased < current_source.len() && !current_source.is_char_boundary(rebased) {
                rebased += 1;
            }
            rebased as u32
        } else {
            shift_shipout_source_offset(previous_source, current_source, source_offset_utf8, 0)
        }
    };
    let derive_path_bounds = |path: &Utf8PathBuf, source_offset_utf8: u32, current_source: &str| {
        let previous_floor = previous_page_metadata[..=previous_page_index]
            .iter()
            .flat_map(|page| page.source_spans.iter())
            .filter(|span| span.file == *path)
            .map(|span| span.end_utf8)
            .max();
        let current_floor = page_metadata[..=current_page_index]
            .iter()
            .flat_map(|page| page.source_spans.iter())
            .filter(|span| span.file == *path)
            .map(|span| span.end_utf8)
            .max();
        let page_bounds = match (previous_floor, current_floor) {
            (Some(previous_floor), Some(current_floor))
                if previous_floor > 0 || current_floor > 0 =>
            {
                Some((previous_floor, current_floor, current_source.len() as u32))
            }
            _ => None,
        };
        let checkpoint_bounds = previous_sources.get(path).and_then(|previous_source| {
            let mut previous_floor = None;
            let mut previous_ceiling = None;
            for checkpoint in previous_module_checkpoints {
                if checkpoint.resume_path.as_ref() == Some(path) {
                    if checkpoint.source_offset_utf8 <= source_offset_utf8 {
                        previous_floor = Some(
                            previous_floor
                                .unwrap_or(0)
                                .max(checkpoint.source_offset_utf8),
                        );
                    } else {
                        previous_ceiling = Some(
                            previous_ceiling
                                .map_or(checkpoint.source_offset_utf8, |ceiling: u32| {
                                    ceiling.min(checkpoint.source_offset_utf8)
                                }),
                        );
                    }
                }
                for frame in &checkpoint.continuation_stack {
                    if &frame.path != path {
                        continue;
                    }
                    if frame.source_offset_utf8 <= source_offset_utf8 {
                        previous_floor =
                            Some(previous_floor.unwrap_or(0).max(frame.source_offset_utf8));
                    } else {
                        previous_ceiling = Some(
                            previous_ceiling.map_or(frame.source_offset_utf8, |ceiling: u32| {
                                ceiling.min(frame.source_offset_utf8)
                            }),
                        );
                    }
                }
            }
            let previous_floor = previous_floor?;
            let previous_ceiling = previous_ceiling.unwrap_or(previous_source.len() as u32);
            let interval = previous_source
                .get(previous_floor as usize..previous_ceiling as usize)
                .filter(|slice| !slice.is_empty())?;
            let mut matches = current_source.match_indices(interval);
            let (current_floor, _) = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            Some((
                previous_floor,
                current_floor as u32,
                current_floor as u32 + interval.len() as u32,
            ))
        });
        let trace_bounds = previous_sources.get(path).and_then(|previous_source| {
            previous_module_traces
                .iter()
                .filter(|trace| trace.path == *path)
                .filter_map(|trace| {
                    let trace_start = trace.source_start_utf8.min(previous_source.len() as u32);
                    let trace_end = if trace.source_end_utf8 > trace_start {
                        trace.source_end_utf8.min(previous_source.len() as u32)
                    } else {
                        previous_source.len() as u32
                    };
                    if source_offset_utf8 < trace_start || source_offset_utf8 > trace_end {
                        return None;
                    }
                    let interval = previous_source
                        .get(trace_start as usize..trace_end as usize)
                        .filter(|slice| !slice.is_empty())?;
                    let mut matches = current_source.match_indices(interval);
                    let (current_start, _) = matches.next()?;
                    if matches.next().is_some() {
                        return None;
                    }
                    Some((
                        trace_start,
                        current_start as u32,
                        current_start as u32 + interval.len() as u32,
                    ))
                })
                .max_by_key(|(trace_start, _, _)| *trace_start)
        });
        trace_bounds.or(checkpoint_bounds).or(page_bounds)
    };
    if let Some(current_source) = current_sources.get(&checkpoint.resume_path) {
        let bounds = derive_path_bounds(
            &checkpoint.resume_path,
            checkpoint.source_offset_utf8,
            current_source,
        );
        checkpoint.source_offset_utf8 = rebase_with_bounds(
            current_source,
            previous_sources
                .get(&checkpoint.resume_path)
                .map(String::as_str),
            checkpoint.source_offset_utf8,
            bounds,
        );
    }
    for frame in &mut checkpoint.continuation_stack {
        if let Some(current_source) = current_sources.get(&frame.path) {
            let bounds = derive_path_bounds(&frame.path, frame.source_offset_utf8, current_source);
            frame.source_offset_utf8 = rebase_with_bounds(
                current_source,
                previous_sources.get(&frame.path).map(String::as_str),
                frame.source_offset_utf8,
                bounds,
            );
        }
    }
}

#[cfg(test)]
fn rebase_shipout_path_offset(
    previous_source: Option<&str>,
    current_source: &str,
    previous_source_offset_utf8: u32,
    previous_page_floor_utf8: u32,
    current_page_floor_utf8: u32,
) -> u32 {
    let previous_offset = previous_source_offset_utf8 as usize;
    if previous_page_floor_utf8 > 0 || current_page_floor_utf8 > 0 {
        let relative_offset = previous_offset.saturating_sub(previous_page_floor_utf8 as usize);
        let shifted = (current_page_floor_utf8 as usize)
            .saturating_add(relative_offset)
            .min(current_source.len());
        let mut aligned = shifted.max(current_page_floor_utf8 as usize);
        while aligned < current_source.len() && !current_source.is_char_boundary(aligned) {
            aligned += 1;
        }
        return aligned as u32;
    }

    shift_shipout_source_offset(
        previous_source,
        current_source,
        previous_source_offset_utf8,
        current_page_floor_utf8,
    )
}

fn parse_depfile(root: &Utf8Path, contents: &str) -> DepTrace {
    let mut normalized = String::with_capacity(contents.len());
    let mut chars = contents.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\\' && matches!(chars.peek(), Some('\n')) {
            chars.next();
            normalized.push(' ');
            continue;
        }
        if character == '\\' && matches!(chars.peek(), Some('\r')) {
            chars.next();
            if matches!(chars.peek(), Some('\n')) {
                chars.next();
            }
            normalized.push(' ');
            continue;
        }
        normalized.push(character);
    }

    let Some((_, deps)) = normalized.split_once(':') else {
        return DepTrace::default();
    };
    let mut inputs = BTreeSet::new();
    for token in deps.split_whitespace() {
        if let Some(path) = relativize_dependency_path(root, token) {
            inputs.insert(path);
        }
    }

    DepTrace::from_inputs(inputs)
}

fn parse_fls(root: &Utf8Path, contents: &str) -> DepTrace {
    let mut inputs = BTreeSet::new();
    for line in contents.lines() {
        let Some(path) = line.strip_prefix("INPUT ") else {
            continue;
        };
        if let Some(path) = relativize_dependency_path(root, path) {
            inputs.insert(path);
        }
    }

    DepTrace::from_inputs(inputs)
}

fn relativize_dependency_path(root: &Utf8Path, token: &str) -> Option<Utf8PathBuf> {
    let candidate = token.trim();
    if candidate.is_empty() {
        return None;
    }

    let candidate = if let Some(relative) = Utf8Path::new(candidate)
        .as_std_path()
        .strip_prefix(root.as_std_path())
        .ok()
        .and_then(Utf8Path::from_path)
    {
        relative.to_path_buf()
    } else {
        normalize_relative_path(Utf8Path::new(candidate)).ok()?
    };

    Some(candidate)
}

fn plan_page_patches(
    previous_pages: &[CheckpointPage],
    current_pages: &[CheckpointPage],
    current_artifacts: &[PagePreviewArtifact],
    unchanged_tail: Option<&UnchangedTail>,
) -> Vec<PagePatchOp> {
    let previous_prefix_len = unchanged_tail
        .map(|tail| tail.previous_page_start)
        .unwrap_or(previous_pages.len());
    let current_prefix_len = unchanged_tail
        .map(|tail| tail.current_page_start)
        .unwrap_or(current_pages.len());
    let previous_prefix = &previous_pages[..previous_prefix_len];
    let current_prefix = &current_pages[..current_prefix_len];
    let overlap = previous_prefix.len().min(current_prefix.len());
    let mut ops = Vec::new();
    let artifact_urls = current_artifacts
        .iter()
        .map(|artifact| {
            (
                artifact.page_id.as_str(),
                (artifact.pdf_url.as_str(), artifact.svg_url.as_deref()),
            )
        })
        .collect::<BTreeMap<_, _>>();

    for index in 0..overlap {
        if previous_prefix[index].content_hash != current_prefix[index].content_hash {
            let (pdf_url, svg_url) = artifact_urls
                .get(current_prefix[index].page_id.as_str())
                .expect("page artifact must exist for current page");
            ops.push(PagePatchOp::ReplacePage {
                index,
                page_id: current_prefix[index].page_id.clone(),
                pdf_url: (*pdf_url).to_string(),
                svg_url: svg_url.map(str::to_string),
            });
        }
    }

    if current_prefix.len() > previous_prefix.len() {
        for (index, page) in current_prefix
            .iter()
            .enumerate()
            .skip(previous_prefix.len())
        {
            let (pdf_url, svg_url) = artifact_urls
                .get(page.page_id.as_str())
                .expect("page artifact must exist for inserted page");
            ops.push(PagePatchOp::InsertPage {
                index,
                page_id: page.page_id.clone(),
                pdf_url: (*pdf_url).to_string(),
                svg_url: svg_url.map(str::to_string),
            });
        }
    } else if previous_prefix.len() > current_prefix.len() {
        for index in (current_prefix.len()..previous_prefix.len()).rev() {
            ops.push(PagePatchOp::DeletePage { index });
        }
    }

    ops
}

#[cfg(test)]
#[path = "live_preview_policy_tests.rs"]
mod live_preview_policy_tests;

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, fs, process::Command, time::Duration};

    use camino::{Utf8Path, Utf8PathBuf};
    use hmr_protocol::{DiagnosticLevel, PagePatchOp, PagePreviewArtifact};
    use tempfile::tempdir;
    use tex_aux::MaterializedRewriteSpan;
    use tex_bootstrap::{ProjectPageMeta, ProjectReplayCheckpoint, run_project};
    use tex_checkpoint::{
        CheckpointKind, CheckpointWriteFailureReason, CheckpointWriteOutcome,
        InputBoundaryCheckpoint, ShipoutCheckpoint, build_checkpoint_bundle,
        build_checkpoint_bundle_with_shipouts, build_checkpoint_bundle_with_snapshots,
        load_checkpoint_bundle, preamble_key_for_source,
    };
    use tex_layout::TextSpan;
    use tex_render_model::{
        DocumentIr, DrawOp, EventBuildContext, EventOrigin, EventProducer, GraphicAssetFormat,
        GraphicAssetRequest, IrBlock, PageDisplayList, PositionedImage, ProvenanceSpan, Rect,
        RenderDiagnosticEvent, RenderEvent, RenderEventEnvelope, RenderEventStream,
        SemanticConfidence, SourceProvenance, TextEvent,
    };
    use tex_tokens::ControlSequenceInterner;
    use tex_vm::{
        Vm, VmDiagnostic, VmDiagnosticKind, VmModuleCheckpointKind, VmReplayFrame,
        compile_format_snapshot,
    };

    use super::{
        ArtifactSourceSpan, BuildMeta, CheckpointAttachmentCounts, CheckpointPage,
        CheckpointSuppressionCounts, CompileRequest, CompilerDriver, DepTrace, PageArtifactMeta,
        PageSyncMapArtifact, PreparedAssetCacheStats, PreviousInternalBuild,
        ResolvedGraphicAssetMaterializer, ResolvedGraphicConverter, SemanticAux,
        SnapshotWritePolicyObservation, StoredModuleCheckpoint, StoredModuleTrace,
        StoredSourceTexts, UnchangedTail, annotate_display_list_image_diagnostics,
        build_renderer_page_state, capture_internal_render_ir,
        capture_internal_render_ir_from_project_root,
        capture_internal_render_ir_from_project_run_with_asset_cache,
        copy_previous_external_aux_files, earliest_changed_offset,
        earliest_changed_rewrite_span_offset, earliest_changed_rewrite_span_source_offset,
        has_fatal_internal_diagnostics, included_pdf_pages, is_external_compiler_warning,
        load_latest_previous_internal_build, map_internal_diagnostics,
        map_missing_graphic_render_diagnostic, materialize_display_list_asset, parse_depfile,
        parse_fls, plan_page_patches, rebase_reused_shipout_checkpoint, rebase_shipout_path_offset,
        remap_render_event_provenance, render_ir_display_list_svg_file_name,
        renderer_unchanged_tail, replay_checkpoint_from_stored, resolve_graphic_asset_materializer,
        run_external_command, save_checkpoint_bundle_observed, save_source_texts,
        select_shipout_replay_plan, select_shipout_replay_plan_with_spans,
        shift_shipout_source_offset, should_capture_shipout_checkpoints,
    };

    #[test]
    fn replay_checks_render_order_payload_and_provenance_but_not_allocator_position() {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.set_entry_source_path("main.tex");
        vm.enable_render_event_capture();
        let clean = vm
            .run_plain(r"\begin{document}First Second\end{document}")
            .render_events;
        assert!(clean.len() >= 3);
        let mut replay = clean.clone();
        for e in &mut replay {
            e.meta.sequence += 2304;
        }
        assert!(super::same_ordered_render_events(&clean, &replay));
        assert!(!super::same_ordered_render_events(&clean, &replay[1..]));
        replay.swap(0, 1);
        assert!(!super::same_ordered_render_events(&clean, &replay));
        replay.swap(0, 1);
        let mut moved = replay.clone();
        moved[0].meta.source = SourceProvenance::file("other.tex", 0, 5);
        assert!(!super::same_ordered_render_events(&clean, &moved));
        let text = replay
            .iter_mut()
            .find_map(|event| match &mut event.event {
                RenderEvent::Text(text) => Some(text),
                _ => None,
            })
            .unwrap();
        text.text.push('!');
        assert!(!super::same_ordered_render_events(&clean, &replay));
    }

    #[test]
    fn checkpoint_write_failure_artifact_preserves_typed_reason() {
        let tempdir = tempdir().expect("tempdir");
        let rev_dir =
            Utf8PathBuf::from_path_buf(tempdir.path().join("rev-1")).expect("UTF-8 revision path");
        fs::create_dir(&rev_dir).expect("create revision directory");
        let checkpoint_path = rev_dir.join("checkpoints.json");
        fs::create_dir(&checkpoint_path).expect("create persist-failure target");
        let mut interner = ControlSequenceInterner::new();
        let snapshot = compile_format_snapshot(&mut interner, r"\def\foo{bar}");
        let bundle =
            build_checkpoint_bundle(1, &snapshot, "preamble", &[]).expect("checkpoint bundle");

        save_checkpoint_bundle_observed(
            Utf8Path::new("main.tex"),
            &rev_dir,
            &checkpoint_path,
            &bundle,
        )
        .expect_err("persist failure must abort compile");

        let outcome: CheckpointWriteOutcome = serde_json::from_slice(
            &fs::read(rev_dir.join("checkpoint-write-outcome.json"))
                .expect("read failure outcome artifact"),
        )
        .expect("decode failure outcome artifact");
        assert_eq!(
            outcome,
            CheckpointWriteOutcome::Failure {
                reason: CheckpointWriteFailureReason::Persist,
            }
        );
    }

    #[test]
    fn shipout_checkpoint_capture_respects_event_clone_budget() {
        assert!(should_capture_shipout_checkpoints(2_000, 24));
        assert!(!should_capture_shipout_checkpoints(31_185, 48));
        assert!(should_capture_shipout_checkpoints(0, 1_000));
        assert!(should_capture_shipout_checkpoints(10_000, 0));
    }

    #[test]
    fn external_warning_detection_ignores_incidental_prose() {
        for warning in [
            "LaTeX Warning: Label(s) may have changed.",
            "Package hyperref Warning: Token not allowed.",
            "pdfLaTeX warning: destination with the same identifier",
            "Warning: generic compiler warning",
        ] {
            assert!(is_external_compiler_warning(warning), "{warning}");
        }
        for ordinary in [
            "This paragraph contains the word warning in ordinary prose.",
            "warning signs were discussed",
            "No warnings were emitted",
        ] {
            assert!(!is_external_compiler_warning(ordinary), "{ordinary}");
        }
    }

    #[test]
    fn external_aux_seed_skips_corrupt_or_missing_newer_revisions() {
        let tempdir = tempdir().expect("tempdir");
        let build_root =
            Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::create_dir_all(build_root.join("rev-1")).expect("rev1");
        fs::create_dir_all(build_root.join("rev-2")).expect("rev2");
        fs::create_dir_all(build_root.join("rev-3")).expect("rev3");
        fs::write(build_root.join("rev-1/main.aux"), "older aux").expect("old aux");
        fs::write(build_root.join("rev-2/main.toc"), "newer toc").expect("new toc");

        copy_previous_external_aux_files(&build_root, 3, "main", &build_root.join("rev-3"));

        assert_eq!(
            fs::read_to_string(build_root.join("rev-3/main.aux")).expect("seeded aux"),
            "older aux"
        );
        assert_eq!(
            fs::read_to_string(build_root.join("rev-3/main.toc")).expect("seeded toc"),
            "newer toc"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_command_timeout_terminates_a_hung_process() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        let result = run_external_command(
            "/bin/sh",
            &["-c".to_string(), "sleep 5".to_string()],
            &root,
            Duration::from_millis(20),
        )
        .await;

        assert!(matches!(result, Err(super::ExternalCommandError::Timeout)));
    }

    #[test]
    fn internal_diagnostic_policy_warns_for_compatibility_definitions_but_not_resource_limits() {
        let compatibility = [
            VmDiagnostic {
                kind: VmDiagnosticKind::UndefinedControlSequence,
                detail: "unknownformat".to_string(),
            },
            VmDiagnostic {
                kind: VmDiagnosticKind::ExplicitError,
                detail: r"newcommand \listofalgorithms already defined".to_string(),
            },
            VmDiagnostic {
                kind: VmDiagnosticKind::ExplicitError,
                detail: r"renewcommand \headrulewidth undefined".to_string(),
            },
            VmDiagnostic {
                kind: VmDiagnosticKind::MissingFile,
                detail: "package legacy.sty".to_string(),
            },
        ];
        assert!(!has_fatal_internal_diagnostics(&compatibility));
        assert!(
            map_internal_diagnostics(Utf8Path::new("main.tex"), &compatibility)
                .iter()
                .all(|diagnostic| diagnostic.level == DiagnosticLevel::Warning)
        );

        let resource_limit = [VmDiagnostic {
            kind: VmDiagnosticKind::ExplicitError,
            detail: "TeX expansion resource limit exceeded".to_string(),
        }];
        assert!(has_fatal_internal_diagnostics(&resource_limit));

        let package_error = [VmDiagnostic {
            kind: VmDiagnosticKind::ExplicitError,
            detail: "package legacy: unsupported option".to_string(),
        }];
        assert!(has_fatal_internal_diagnostics(&package_error));
        assert_eq!(
            map_internal_diagnostics(Utf8Path::new("main.tex"), &package_error)[0].level,
            DiagnosticLevel::Error
        );
    }

    #[test]
    fn included_pdf_page_ranges_expand_in_declared_order() {
        assert_eq!(
            included_pdf_pages(Some("pages=1-last"), 4),
            vec![1, 2, 3, 4]
        );
        assert_eq!(
            included_pdf_pages(Some("pages={1,3-4,last},fitpaper=true"), 5),
            vec![1, 3, 4, 5]
        );
        assert_eq!(included_pdf_pages(Some("pages=3-1"), 3), vec![3, 2, 1]);
    }

    #[test]
    fn render_ir_display_list_svg_file_names_escape_path_unsafe_page_ids() {
        assert_eq!(
            render_ir_display_list_svg_file_name("page/../evil id"),
            "display-list-page-page_2f_2e_2e_2fevil_20id.svg"
        );
        assert_eq!(
            render_ir_display_list_svg_file_name("abc-XYZ_09"),
            "display-list-page-abc-XYZ_09.svg"
        );
    }

    #[test]
    fn failed_external_conversion_remains_visible_but_is_not_persistently_cacheable() {
        let request = GraphicAssetRequest {
            asset_ref: "figures/broken.pdf".to_string(),
            source_format: Some(GraphicAssetFormat::Pdf),
            page_selection: None,
            asset_hash: Some("blake3:broken".to_string()),
        };
        let source_bytes = b"%PDF-broken".to_vec();
        let materializer = ResolvedGraphicAssetMaterializer::External {
            ghostscript: Some(ResolvedGraphicConverter {
                program: std::path::PathBuf::from("/definitely/missing/ghostscript"),
            }),
            pdftoppm: None,
        };

        let (materialized, cacheable) = materialize_display_list_asset(
            &request,
            source_bytes.clone(),
            &BTreeMap::new(),
            None,
            &materializer,
        )
        .expect("fallback materialization");

        assert_eq!(materialized.bytes, source_bytes);
        assert_eq!(materialized.format, GraphicAssetFormat::Pdf);
        assert!(!cacheable);
    }

    #[test]
    fn valid_pdf_prepares_direct_form_without_external_converters() {
        let request = GraphicAssetRequest {
            asset_ref: "figures/vector.pdf".to_string(),
            source_format: Some(GraphicAssetFormat::Pdf),
            page_selection: None,
            asset_hash: Some("blake3:pdf".to_string()),
        };
        let source_bytes = tex_pdf::render_display_list_pdf(&[PageDisplayList {
            page_id: "page-1".to_string(),
            width_pt: 144.0,
            height_pt: 72.0,
            ops: Vec::new(),
            source_spans: Vec::new(),
            content_hash: "page-hash".to_string(),
        }]);
        let materializer = ResolvedGraphicAssetMaterializer::External {
            ghostscript: None,
            pdftoppm: None,
        };

        let (materialized, cacheable) = materialize_display_list_asset(
            &request,
            source_bytes,
            &BTreeMap::new(),
            None,
            &materializer,
        )
        .expect("direct PDF materialization");

        assert_eq!(materialized.format, GraphicAssetFormat::Pdf);
        assert!(materialized.pdf_form.is_some());
        assert!(materialized.raster_fallback.is_none());
        assert!(!cacheable);
    }

    #[test]
    fn direct_pdf_keeps_pdftoppm_fallback_when_ghostscript_fails() {
        let Ok(pdftoppm) = which::which("pdftoppm") else {
            return;
        };
        let request = GraphicAssetRequest {
            asset_ref: "figures/vector.pdf".to_string(),
            source_format: Some(GraphicAssetFormat::Pdf),
            page_selection: None,
            asset_hash: Some("blake3:pdf".to_string()),
        };
        let source_bytes = tex_pdf::render_display_list_pdf(&[PageDisplayList {
            page_id: "page-1".to_string(),
            width_pt: 144.0,
            height_pt: 72.0,
            ops: Vec::new(),
            source_spans: Vec::new(),
            content_hash: "page-hash".to_string(),
        }]);
        let materializer = ResolvedGraphicAssetMaterializer::External {
            ghostscript: Some(ResolvedGraphicConverter {
                program: std::path::PathBuf::from("/definitely/missing/ghostscript"),
            }),
            pdftoppm: Some(ResolvedGraphicConverter { program: pdftoppm }),
        };

        let (materialized, cacheable) = materialize_display_list_asset(
            &request,
            source_bytes,
            &BTreeMap::new(),
            None,
            &materializer,
        )
        .expect("pdftoppm fallback materialization");

        assert_eq!(materialized.format, GraphicAssetFormat::Pdf);
        assert!(materialized.pdf_form.is_some());
        assert!(
            materialized
                .raster_fallback
                .as_ref()
                .is_some_and(|fallback| {
                    fallback.format == GraphicAssetFormat::Png && !fallback.bytes.is_empty()
                })
        );
        assert!(!cacheable);
    }

    #[test]
    fn byte_detected_svg_still_uses_the_vector_materializer() {
        let request = GraphicAssetRequest {
            asset_ref: "figures/extensionless".to_string(),
            source_format: None,
            page_selection: None,
            asset_hash: Some("blake3:extensionless".to_string()),
        };
        let source_bytes =
            br#"<svg width="20" height="10"><text x="1" y="5">Detected</text></svg>"#.to_vec();
        let materializer = resolve_graphic_asset_materializer(
            &request,
            GraphicAssetFormat::from_bytes(&source_bytes),
        );
        assert!(matches!(
            materializer,
            ResolvedGraphicAssetMaterializer::Svg
        ));

        let (materialized, cacheable) = materialize_display_list_asset(
            &request,
            source_bytes,
            &BTreeMap::new(),
            None,
            &materializer,
        )
        .expect("extensionless SVG materialization");
        assert!(materialized.vector_scene.is_some());
        assert!(cacheable);
    }

    #[test]
    fn byte_detected_pdf_uses_the_direct_external_materializer() {
        let request = GraphicAssetRequest {
            asset_ref: "figures/extensionless".to_string(),
            source_format: None,
            page_selection: None,
            asset_hash: Some("blake3:extensionless-pdf".to_string()),
        };
        let source_bytes = tex_pdf::render_display_list_pdf(&[PageDisplayList {
            page_id: "page-1".to_string(),
            width_pt: 144.0,
            height_pt: 72.0,
            ops: Vec::new(),
            source_spans: Vec::new(),
            content_hash: "page-hash".to_string(),
        }]);

        let materializer = resolve_graphic_asset_materializer(
            &request,
            GraphicAssetFormat::from_bytes(&source_bytes),
        );

        assert!(matches!(
            materializer,
            ResolvedGraphicAssetMaterializer::External { .. }
        ));
    }

    #[test]
    fn internal_render_ir_artifacts_escape_path_unsafe_display_list_page_ids() {
        let mut capture = capture_internal_render_ir(
            "main.tex",
            r"\begin{document}Hello world.\end{document}",
            &SemanticAux::default(),
        );
        capture.page_display_lists[0].page_id = "page/../evil id".to_string();
        let tempdir = tempdir().expect("tempdir");
        let output_dir =
            Utf8PathBuf::from_path_buf(tempdir.path().join("render-ir")).expect("utf8 tempdir");

        let paths = capture
            .write_debug_artifacts(&output_dir)
            .expect("write render-ir artifacts");
        let expected_svg_file = "display-list-page-page_2f_2e_2e_2fevil_20id.svg";

        assert_eq!(
            paths.display_list_svgs,
            vec![output_dir.join(expected_svg_file)]
        );
        assert!(output_dir.join(expected_svg_file).exists());
        assert!(!output_dir.join("display-list-page-page").exists());
        assert!(!output_dir.join("evil id.svg").exists());
    }

    #[test]
    fn internal_render_ir_capture_builds_events_and_ir_without_pdf_path() {
        let capture = capture_internal_render_ir(
            "main.tex",
            r"\title{A Paper}\begin{document}\maketitle\section{Intro}Hello \cite{key}.\end{document}",
            &SemanticAux::default(),
        );

        assert!(
            capture
                .events
                .events
                .iter()
                .any(|event| matches!(&event.event, RenderEvent::FlushTitleBlock(_)))
        );
        assert!(capture.document_ir.extracted_text().contains("A Paper"));
        assert!(capture.document_ir.extracted_text().contains("Intro"));
        assert!(capture.document_ir.extracted_text().contains("[?]"));
        assert_eq!(capture.page_display_lists.len(), 1);
        assert!(String::from_utf8_lossy(&capture.display_list_pdf).contains("(A Paper) Tj"));
        assert!(!capture.legacy_output.is_empty());
    }

    #[test]
    fn project_run_render_ir_capture_uses_supplied_replayed_events() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("main.tex"),
            r"\documentclass{article}\title{Original source text.}\begin{document}\maketitle\end{document}",
        )
        .expect("main");

        let world = tex_world::ProjectWorld::load(root.clone()).expect("world");
        let mut run = run_project(&world).expect("project run");
        let mut replayed_event = run.render_events.first().cloned().expect("captured event");
        replayed_event.event = RenderEvent::Text(TextEvent {
            text: "Replayed event text.".to_string(),
        });
        run.render_events = vec![replayed_event];

        let capture = capture_internal_render_ir_from_project_run_with_asset_cache(
            &root,
            &run,
            &SemanticAux::default(),
            &BTreeMap::new(),
            root.join("asset-cache"),
            true,
        )
        .expect("render IR capture");
        let extracted = capture.document_ir.extracted_text();

        assert!(extracted.contains("Replayed event text."));
        assert!(!extracted.contains("Original source text."));
    }

    #[test]
    fn materialized_render_event_provenance_maps_back_to_source_offsets() {
        let mut events = vec![RenderEventEnvelope::from_scanner_recovery(
            1,
            RenderEvent::Text(TextEvent {
                text: "abc[1]def".to_string(),
            }),
            SourceProvenance::file("main.tex", 0, 9),
        )];
        let rewrite_spans = BTreeMap::from([(
            Utf8PathBuf::from("main.tex"),
            vec![MaterializedRewriteSpan {
                start_utf8: 3,
                end_utf8: 11,
                output_start_utf8: 3,
                output_end_utf8: 6,
                rendered: "[1]".to_string(),
            }],
        )]);

        remap_render_event_provenance(&mut events, &rewrite_spans);

        let tex_render_model::ProvenanceSpan::File(span) = &events[0].meta.source.primary else {
            panic!("text event must retain file provenance");
        };
        assert_eq!(span.start_utf8, 0);
        assert_eq!(span.end_utf8, 14);
    }

    #[test]
    fn internal_render_ir_capture_uses_structured_table_events() {
        let capture = capture_internal_render_ir(
            "main.tex",
            r"\begin{document}\begin{tabular}{lr}Alpha & 1 \\ Beta & 2\end{tabular}\end{document}",
            &SemanticAux::default(),
        );

        let table_event = capture
            .events
            .events
            .iter()
            .find_map(|event| match &event.event {
                RenderEvent::Table(table) => Some(table),
                _ => None,
            })
            .expect("structured table event");
        assert_eq!(table_event.rows.len(), 2);
        assert!(!capture.events.events.iter().any(|event| matches!(
            &event.event,
            RenderEvent::RawFallback(fallback)
                if fallback.environment.as_deref() == Some("tabular")
        )));
        assert!(matches!(
            capture.document_ir.blocks.as_slice(),
            [IrBlock::Table(table)] if table.rows.len() == 2
        ));
    }

    #[test]
    fn internal_render_ir_keeps_core_relations_visible_in_inline_and_display_math() {
        let capture = capture_internal_render_ir(
            "main.tex",
            r"\begin{document}Inline \(a\le b\ge c\neq d\).\[x\le y\ge z\neq 0\]\end{document}",
            &SemanticAux::default(),
        );
        let pdf = String::from_utf8_lossy(&capture.display_list_pdf);

        // CMSY has 024 and 025, and the slash of a not-equal sign in 066.
        for encoded in [r"(\024) Tj", r"(\025) Tj", "BDC (6) Tj /F1 "] {
            assert_eq!(
                pdf.matches(encoded).count(),
                2,
                "{encoded} is for the inline and the displayed relation"
            );
        }
        assert!(
            !pdf.contains("(?) Tj"),
            "relation expression collapsed to ?"
        );

        if let Ok(pdftotext) = which::which("pdftotext") {
            let tempdir = tempdir().expect("tempdir");
            let pdf_path = tempdir.path().join("relations.pdf");
            fs::write(&pdf_path, &capture.display_list_pdf).expect("write relation PDF");
            let output = Command::new(pdftotext)
                .arg(&pdf_path)
                .arg("-")
                .output()
                .expect("run pdftotext");
            assert!(output.status.success(), "pdftotext failed: {output:?}");
            let extracted = String::from_utf8_lossy(&output.stdout);
            for relation in ['≤', '≥', '≠'] {
                assert!(
                    extracted.contains(relation),
                    "missing {relation} in extracted text: {extracted:?}"
                );
            }
        }
    }

    #[test]
    fn internal_render_ir_expands_included_pdf_into_dedicated_pages() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        let source_pdf = tex_pdf::render_display_list_pdf(&[
            PageDisplayList {
                page_id: "source-1".to_string(),
                width_pt: 200.0,
                height_pt: 100.0,
                ops: Vec::new(),
                source_spans: Vec::new(),
                content_hash: "source-hash-1".to_string(),
            },
            PageDisplayList {
                page_id: "source-2".to_string(),
                width_pt: 200.0,
                height_pt: 100.0,
                ops: Vec::new(),
                source_spans: Vec::new(),
                content_hash: "source-hash-2".to_string(),
            },
        ]);
        fs::write(root.join("paper.pdf"), source_pdf).expect("source PDF");
        fs::write(
            root.join("main.tex"),
            r"\documentclass[a4paper]{article}\usepackage{pdfpages}\begin{document}\includepdf[pages=1-last]{paper.pdf}\end{document}",
        )
        .expect("source TeX");

        let capture = capture_internal_render_ir_from_project_root(
            &root,
            "main.tex",
            &SemanticAux::default(),
        )
        .expect("capture included PDF");

        let included_events = capture
            .events
            .events
            .iter()
            .filter_map(|event| match &event.event {
                RenderEvent::IncludePdf(graphic) => graphic
                    .page_selection
                    .as_ref()
                    .and_then(|selection| selection.page),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(included_events, vec![1, 2]);
        assert_eq!(
            capture
                .events
                .events
                .iter()
                .map(|event| event.meta.sequence)
                .collect::<Vec<_>>(),
            (1..=capture.events.events.len() as u64).collect::<Vec<_>>()
        );
        assert!(
            capture
                .document_ir
                .blocks
                .iter()
                .all(|block| matches!(block, IrBlock::IncludedPdfPage(_)))
        );
        assert_eq!(capture.page_display_lists.len(), 2);
        assert!(capture.page_display_lists.iter().all(|page| {
            page.ops
                .iter()
                .filter(|op| matches!(op, DrawOp::Image(_)))
                .count()
                == 1
        }));
        assert_eq!(capture.materialized_assets.len(), 2);
        assert!(
            capture
                .materialized_assets
                .values()
                .all(|asset| asset.pdf_form.is_some())
        );
    }

    #[test]
    fn diagnostic_display_list_page_ids_use_content_occurrence_not_absolute_page_index() {
        let source = SourceProvenance::generated("test", "display-list diagnostic test");
        let image_page = |page_id: &str, content_hash: &str, asset_ref: &str| PageDisplayList {
            page_id: page_id.to_string(),
            width_pt: 612.0,
            height_pt: 792.0,
            ops: vec![DrawOp::Image(PositionedImage {
                rect: Rect {
                    x: 72.0,
                    y: 72.0,
                    width: 100.0,
                    height: 100.0,
                },
                asset_ref: asset_ref.to_string(),
                asset_format: None,
                page_selection: None,
                asset_hash: None,
                natural_width_pt: None,
                natural_height_pt: None,
                crop: None,
                scale: None,
                rotation: None,
                diagnostic: None,
                source: source.clone(),
            })],
            source_spans: Vec::new(),
            content_hash: content_hash.to_string(),
        };
        let events = RenderEventStream::new(
            Some("diagnostic-page-id".to_string()),
            vec![
                RenderEventEnvelope::try_from_origin(
                    RenderEvent::Diagnostic(RenderDiagnosticEvent::missing_graphic_asset(
                        "Asset is unavailable",
                        "figures/missing.png",
                    )),
                    EventBuildContext::new(1, source.clone()),
                    EventOrigin::diagnostic_unknown(),
                )
                .expect("synthetic compiler diagnostic must use a valid event origin"),
            ],
        );
        assert_eq!(events.events[0].meta.producer, EventProducer::Unknown);
        assert_eq!(events.events[0].meta.confidence, SemanticConfidence::Low);

        let mut original = vec![
            image_page("first", "first-hash", "figures/missing.png"),
            image_page("tail", "tail-hash", "figures/tail.png"),
            image_page("dup-a", "duplicate-hash", "figures/missing.png"),
            image_page("dup-b", "duplicate-hash", "figures/missing.png"),
        ];
        let mut shifted = vec![
            image_page("first", "first-hash", "figures/missing.png"),
            image_page("inserted", "inserted-hash", "figures/inserted.png"),
            image_page("tail", "tail-hash", "figures/tail.png"),
            image_page("dup-a", "duplicate-hash", "figures/missing.png"),
            image_page("dup-b", "duplicate-hash", "figures/missing.png"),
        ];

        annotate_display_list_image_diagnostics(&events, &mut original);
        annotate_display_list_image_diagnostics(&events, &mut shifted);

        for page in original.iter().chain(&shifted) {
            for image in page.ops.iter().filter_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/missing.png" => Some(image),
                _ => None,
            }) {
                assert_eq!(image.diagnostic.as_deref(), Some("Asset is unavailable"));
            }
        }

        let misleading_diagnostic: RenderDiagnosticEvent =
            serde_json::from_value(serde_json::json!({
                "message": "missing graphic asset figures/missing.png",
                "code": "missing_input",
                "asset_ref": "figures/missing.png"
            }))
            .expect("decode mismatched diagnostic fixture");
        let misleading_events = RenderEventStream::new(
            Some("misleading-diagnostic".to_string()),
            vec![
                RenderEventEnvelope::try_from_origin(
                    RenderEvent::Diagnostic(misleading_diagnostic),
                    EventBuildContext::new(1, source.clone()),
                    EventOrigin::diagnostic_unknown(),
                )
                .expect("misleading diagnostic fixture must use a valid origin"),
            ],
        );
        let mut ignored = vec![image_page("ignored", "ignored-hash", "figures/missing.png")];
        annotate_display_list_image_diagnostics(&misleading_events, &mut ignored);
        let DrawOp::Image(ignored_image) = &ignored[0].ops[0] else {
            unreachable!("fixture image changed variant");
        };
        assert_eq!(ignored_image.diagnostic, None);
        assert_eq!(ignored[0].content_hash, "ignored-hash");
        assert_eq!(ignored[0].page_id, "ignored");

        let original_tail = original
            .iter()
            .find(|page| {
                page.ops.iter().any(|op| {
                    matches!(
                        op,
                        DrawOp::Image(image) if image.asset_ref == "figures/tail.png"
                    )
                })
            })
            .expect("original tail page");
        let shifted_tail = shifted
            .iter()
            .find(|page| {
                page.ops.iter().any(|op| {
                    matches!(
                        op,
                        DrawOp::Image(image) if image.asset_ref == "figures/tail.png"
                    )
                })
            })
            .expect("shifted tail page");
        assert_eq!(original_tail.content_hash, shifted_tail.content_hash);
        assert_eq!(original_tail.page_id, shifted_tail.page_id);

        let duplicate_hash = original[2].content_hash.clone();
        let original_duplicates = original
            .iter()
            .filter(|page| page.content_hash == duplicate_hash)
            .collect::<Vec<_>>();
        let shifted_duplicates = shifted
            .iter()
            .filter(|page| page.content_hash == duplicate_hash)
            .collect::<Vec<_>>();
        assert_eq!(original_duplicates.len(), 2);
        assert_eq!(shifted_duplicates.len(), 2);
        assert_eq!(
            original_duplicates[0].content_hash,
            original_duplicates[1].content_hash
        );
        assert_ne!(
            original_duplicates[0].page_id,
            original_duplicates[1].page_id
        );
        assert_eq!(
            original_duplicates[0].page_id,
            shifted_duplicates[0].page_id
        );
        assert_eq!(
            original_duplicates[1].page_id,
            shifted_duplicates[1].page_id
        );
    }

    #[test]
    fn missing_graphic_hmr_adapter_uses_typed_identity_and_keeps_display_message() {
        let source = SourceProvenance::file("sections/body.tex", 4, 20);
        let envelope = RenderEventEnvelope::try_from_origin(
            RenderEvent::Diagnostic(RenderDiagnosticEvent::missing_graphic_asset(
                "Asset is unavailable",
                "figures/missing.png",
            )),
            EventBuildContext::new(1, source.clone()),
            EventOrigin::diagnostic_unknown(),
        )
        .expect("typed diagnostic fixture must use a valid origin");

        let mapped = map_missing_graphic_render_diagnostic(&envelope)
            .expect("typed missing graphic must project to HMR");
        assert_eq!(mapped.level, DiagnosticLevel::Warning);
        assert_eq!(mapped.file.as_deref(), Some("sections/body.tex"));
        assert_eq!(mapped.line, None);
        assert_eq!(mapped.message, "Asset is unavailable");

        let misleading_diagnostic: RenderDiagnosticEvent =
            serde_json::from_value(serde_json::json!({
                "message": "missing graphic asset figures/missing.png",
                "code": "missing_input",
                "asset_ref": "figures/missing.png"
            }))
            .expect("decode mismatched diagnostic fixture");
        let misleading_envelope = RenderEventEnvelope::try_from_origin(
            RenderEvent::Diagnostic(misleading_diagnostic),
            EventBuildContext::new(2, source),
            EventOrigin::diagnostic_unknown(),
        )
        .expect("misleading diagnostic fixture must use a valid origin");
        assert_eq!(
            map_missing_graphic_render_diagnostic(&misleading_envelope),
            None
        );
    }

    #[test]
    fn renderer_page_state_keeps_identity_geometry_and_stable_tail_together() {
        let image_page =
            |page_id: &str, content_hash: &str, y: f32, source_start: u32| PageDisplayList {
                page_id: page_id.to_string(),
                width_pt: 300.0,
                height_pt: 400.0,
                ops: vec![DrawOp::Image(PositionedImage {
                    rect: Rect {
                        x: 20.0,
                        y,
                        width: 120.0,
                        height: 60.0,
                    },
                    asset_ref: "figure.png".to_string(),
                    asset_format: Some(GraphicAssetFormat::Png),
                    page_selection: None,
                    asset_hash: None,
                    natural_width_pt: Some(120.0),
                    natural_height_pt: Some(60.0),
                    crop: None,
                    scale: None,
                    rotation: None,
                    diagnostic: None,
                    source: SourceProvenance::file("main.tex", source_start, source_start + 10),
                })],
                source_spans: vec![tex_render_model::SourceSpan {
                    path: "main.tex".into(),
                    start_utf8: source_start,
                    end_utf8: source_start + 10,
                }],
                content_hash: content_hash.to_string(),
            };
        let previous = vec![
            image_page("old", "old-hash", 10.0, 0),
            image_page("stable", "stable-hash", 80.0, 20),
        ];
        let current = vec![
            image_page("new-a", "new-a-hash", 20.0, 0),
            image_page("new-b", "new-b-hash", 50.0, 10),
            image_page("stable", "stable-hash", 80.0, 20),
        ];
        let pdf_paths = BTreeMap::from([
            ("new-a".to_string(), "rev-2/pages/new-a.pdf".into()),
            ("new-b".to_string(), "rev-2/pages/new-b.pdf".into()),
            ("stable".to_string(), "rev-1/pages/stable.pdf".into()),
        ]);

        let previous_state = build_renderer_page_state(&previous, &BTreeMap::new(), 1);
        let current_state = build_renderer_page_state(&current, &pdf_paths, 2);
        let tail = renderer_unchanged_tail(1, &previous_state.pages, &current_state.pages)
            .expect("stable renderer tail");

        assert_eq!(tail.previous_page_start, 1);
        assert_eq!(tail.current_page_start, 2);
        assert_eq!(tail.page_count, 1);
        assert_eq!(current_state.metadata[2].page_id, "stable");
        assert_eq!(
            current_state.metadata[2].pdf_artifact_path,
            Utf8PathBuf::from("rev-1/pages/stable.pdf")
        );
        assert_eq!(current_state.metadata[0].text_start_utf8, 0);
        assert_eq!(current_state.metadata[0].text_end_utf8, 1);
        assert_eq!(current_state.metadata[1].text_start_utf8, 2);
        assert_eq!(current_state.syncmap[1].page_id, "new-b");
        assert_eq!(current_state.syncmap[1].items.len(), 1);
        assert_eq!(current_state.syncmap[1].items[0].output_start_utf8, 0);
        assert_eq!(current_state.syncmap[1].items[0].output_end_utf8, 1);
        assert_eq!(current_state.syncmap[1].items[0].left_px, 20);
        assert_eq!(current_state.syncmap[1].items[0].right_px, 140);
        assert_eq!(current_state.syncmap[1].items[0].top_px, 50);
        assert_eq!(current_state.syncmap[1].items[0].bottom_px, 110);
    }

    #[tokio::test]
    async fn internal_compiler_uses_display_lists_as_authoritative_page_model() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("main.tex"),
            r"\title{A Paper}\begin{document}\maketitle\section{Intro}Hello.\end{document}",
        )
        .expect("main tex");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let outcome = CompilerDriver::new(Some("internal".to_string()), Vec::new())
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.tex")],
            })
            .await
            .expect("internal compile");

        let first_page = outcome
            .page_artifacts
            .first()
            .expect("internal compiler page artifact");
        let display_lists = serde_json::from_slice::<Vec<PageDisplayList>>(
            &fs::read(build_root.join("rev-1/render-ir/page-display-list.json"))
                .expect("read page display-list artifact"),
        )
        .expect("parse page display-list artifact");
        let page_metadata = serde_json::from_slice::<Vec<PageArtifactMeta>>(
            &fs::read(build_root.join("rev-1/page-metadata.json"))
                .expect("read renderer page metadata"),
        )
        .expect("parse renderer page metadata");
        let page_syncmap = serde_json::from_slice::<Vec<PageSyncMapArtifact>>(
            &fs::read(build_root.join("rev-1/page-syncmap.json"))
                .expect("read renderer page syncmap"),
        )
        .expect("parse renderer page syncmap");
        let execution_page_metadata = serde_json::from_slice::<Vec<PageArtifactMeta>>(
            &fs::read(build_root.join("rev-1/execution-page-metadata.json"))
                .expect("read execution page metadata"),
        )
        .expect("parse execution page metadata");
        let first_display_list_svg =
            render_ir_display_list_svg_file_name(&display_lists[0].page_id);
        assert_eq!(outcome.renderer_page_metadata, page_metadata);
        assert_eq!(outcome.page_metadata, execution_page_metadata);
        assert_eq!(outcome.page_artifacts.len(), display_lists.len());
        assert_eq!(page_metadata.len(), display_lists.len());
        assert_eq!(page_syncmap.len(), display_lists.len());
        assert!(!execution_page_metadata.is_empty());
        assert!(
            execution_page_metadata
                .iter()
                .all(|page| page.pdf_artifact_path.as_str().is_empty())
        );
        for (((display_list, metadata), syncmap), artifact) in display_lists
            .iter()
            .zip(&page_metadata)
            .zip(&page_syncmap)
            .zip(&outcome.page_artifacts)
        {
            assert_eq!(metadata.page_id, display_list.page_id);
            assert_eq!(syncmap.page_id, display_list.page_id);
            assert_eq!(artifact.page_id, display_list.page_id);
            assert!(artifact.pdf_url.ends_with(&format!(
                "/artifacts/rev/1/pages/{}.pdf",
                display_list.page_id
            )));
            assert!(
                artifact
                    .svg_url
                    .as_deref()
                    .is_some_and(|url| url.ends_with(&format!(
                        "/artifacts/rev/1/pages/{}.svg",
                        display_list.page_id
                    )))
            );
            assert!(
                build_root
                    .join(format!("rev-1/pages/{}.pdf", display_list.page_id))
                    .exists()
            );
            assert!(
                build_root
                    .join(format!("rev-1/pages/{}.svg", display_list.page_id))
                    .exists()
            );
        }
        assert_eq!(
            fs::read(&outcome.pdf_path).expect("read production PDF"),
            fs::read(build_root.join("rev-1/render-ir/display-list.pdf"))
                .expect("read display-list PDF")
        );
        assert!(first_page.pdf_url.contains("/artifacts/rev/1/pages/"));
        assert!(
            first_page
                .svg_url
                .as_deref()
                .is_some_and(|url| !url.contains("/render-ir/"))
        );
        assert!(
            build_root
                .join("rev-1/render-ir")
                .join(&first_display_list_svg)
                .exists()
        );
    }

    #[tokio::test]
    async fn internal_compiler_rebuilds_source_when_muskip_snapshots_are_suppressed() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        let source = concat!(
            r"\newmuskip\dynamic\dynamic=2mu",
            r"\muskipdef\fixed=17\fixed=3mu",
            r"\begin{document}[\the\dynamic][\the\fixed]\end{document}",
        );
        fs::write(root.join("main.tex"), source).expect("main tex");
        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let driver = CompilerDriver::new(Some("internal".to_string()), Vec::new());

        let first = driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest: manifest.clone(),
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.tex")],
            })
            .await
            .expect("first muskip compile");
        assert_eq!(first.reused_checkpoint_id, None);
        let first_output = fs::read_to_string(build_root.join("rev-1/render-ir/legacy-output.txt"))
            .expect("first legacy output");
        assert!(first_output.contains("[2mu][3mu]"), "{first_output:?}");
        let first_checkpoints = load_checkpoint_bundle(&build_root.join("rev-1/checkpoints.json"))
            .expect("first checkpoint bundle");
        assert!(!first_checkpoints.checkpoints.is_empty());
        assert!(first_checkpoints.checkpoints.iter().all(|checkpoint| {
            !checkpoint.meta.snapshot_attached && checkpoint.snapshot_for_restore().is_none()
        }));
        let first_build_meta: serde_json::Value = serde_json::from_slice(
            &fs::read(build_root.join("rev-1/build-meta.json")).expect("read first build meta"),
        )
        .expect("decode first build meta");
        assert_eq!(
            first_build_meta["checkpoint_writer_policy"],
            serde_json::json!("legacy_only")
        );
        assert_eq!(
            first_build_meta["checkpoint_attachment_counts"],
            serde_json::json!({
                "none": first_checkpoints.checkpoints.len(),
                "legacy": 0,
                "versioned": 0,
            })
        );
        assert_eq!(
            first_build_meta["checkpoint_suppression_counts"],
            serde_json::json!({
                "unsafe_continuation": 0,
                "unsupported_capabilities": first_checkpoints.checkpoints.len(),
            })
        );
        assert_eq!(
            first_build_meta["checkpoint_write_outcome"]["status"],
            serde_json::json!("success")
        );
        assert!(
            first_build_meta["checkpoint_write_outcome"]["uncompressed_bytes"]
                .as_u64()
                .is_some_and(|bytes| bytes > 0)
        );
        assert!(
            first_build_meta["checkpoint_write_outcome"]["persisted_bytes"]
                .as_u64()
                .is_some_and(|bytes| bytes > 0)
        );
        let first_write_outcome: serde_json::Value = serde_json::from_slice(
            &fs::read(build_root.join("rev-1/checkpoint-write-outcome.json"))
                .expect("read checkpoint write outcome"),
        )
        .expect("decode checkpoint write outcome");
        assert_eq!(
            first_write_outcome,
            first_build_meta["checkpoint_write_outcome"]
        );
        let mut future_policy_build_meta = first_build_meta.clone();
        future_policy_build_meta["checkpoint_writer_policy"] =
            serde_json::json!("future_versioned_muskip");
        let future_policy_build_meta: BuildMeta = serde_json::from_value(future_policy_build_meta)
            .expect("decode future checkpoint writer policy observation");
        assert_eq!(
            serde_json::to_value(future_policy_build_meta.checkpoint_writer_policy)
                .expect("re-encode future policy observation"),
            serde_json::json!("future_versioned_muskip")
        );
        let mut legacy_build_meta = first_build_meta.clone();
        legacy_build_meta
            .as_object_mut()
            .expect("build meta object")
            .remove("checkpoint_writer_policy");
        legacy_build_meta
            .as_object_mut()
            .expect("build meta object")
            .remove("checkpoint_attachment_counts");
        legacy_build_meta
            .as_object_mut()
            .expect("build meta object")
            .remove("checkpoint_suppression_counts");
        legacy_build_meta
            .as_object_mut()
            .expect("build meta object")
            .remove("checkpoint_write_outcome");
        let legacy_build_meta: BuildMeta = serde_json::from_value(legacy_build_meta)
            .expect("decode build metadata written before checkpoint observability");
        assert_eq!(
            legacy_build_meta.checkpoint_writer_policy,
            SnapshotWritePolicyObservation::LegacyOnly
        );
        assert_eq!(
            legacy_build_meta.checkpoint_attachment_counts,
            CheckpointAttachmentCounts::default()
        );
        assert_eq!(
            legacy_build_meta.checkpoint_suppression_counts,
            CheckpointSuppressionCounts::default()
        );
        assert_eq!(
            legacy_build_meta.checkpoint_write_outcome,
            CheckpointWriteOutcome::NotAttempted
        );

        fs::write(root.join("main.tex"), format!("{source}% revision two"))
            .expect("update main tex");
        let second = driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 2,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.tex")],
            })
            .await
            .expect("second muskip compile");

        assert_eq!(second.reused_checkpoint_id, None);
        let second_output =
            fs::read_to_string(build_root.join("rev-2/render-ir/legacy-output.txt"))
                .expect("second legacy output");
        assert_eq!(second_output, first_output);
        let second_checkpoints = load_checkpoint_bundle(&build_root.join("rev-2/checkpoints.json"))
            .expect("second checkpoint bundle");
        assert!(second_checkpoints.checkpoints.iter().all(|checkpoint| {
            !checkpoint.meta.snapshot_attached && checkpoint.snapshot_for_restore().is_none()
        }));
    }

    #[tokio::test]
    async fn internal_compiler_executes_raw_jobname_bibliography_in_vm() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        let bibliography_source = concat!(
            r"\begin{thebibliography}{1}",
            r"\iffalse\bibitem{wrong}Wrong entry.\fi",
            r"\bibitem{alpha}Executed entry.",
            r"\end{thebibliography}",
        );
        fs::write(
            root.join("main.tex"),
            r"\begin{document}Before.\bibliography{refs}After.\end{document}",
        )
        .expect("main tex");
        fs::write(root.join("main.bbl"), bibliography_source).expect("main bbl");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let outcome = CompilerDriver::new(Some("internal".to_string()), Vec::new())
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.tex"), Utf8PathBuf::from("main.bbl")],
            })
            .await
            .expect("internal compile");

        let events = serde_json::from_slice::<RenderEventStream>(
            &fs::read(build_root.join("rev-1/render-ir/events.json")).expect("read render events"),
        )
        .expect("parse render events");
        let bibliography_items = events
            .events
            .iter()
            .filter_map(|event| match &event.event {
                RenderEvent::BibliographyItem(item) => Some((item, &event.meta)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(bibliography_items.len(), 1, "{:#?}", events.events);
        assert_eq!(bibliography_items[0].0.key, "alpha");
        assert_eq!(bibliography_items[0].0.text, "Executed entry.");
        assert_eq!(bibliography_items[0].1.producer, EventProducer::Primitive);
        assert_eq!(bibliography_items[0].1.confidence, SemanticConfidence::High);
        assert!(matches!(
            &bibliography_items[0].1.source.primary,
            ProvenanceSpan::File(span) if span.path == Utf8PathBuf::from("main.bbl")
        ));
        assert!(
            outcome
                .dep_trace
                .inputs
                .contains(&Utf8PathBuf::from("main.bbl"))
        );

        let sources_payload =
            fs::read(build_root.join("rev-1/sources.json")).expect("read source snapshots");
        let sources_json = serde_json::from_slice::<serde_json::Value>(&sources_payload)
            .expect("parse source JSON");
        let persisted_module_checkpoints = sources_json["module_checkpoints"]
            .as_array()
            .expect("module checkpoint array");
        assert!(!persisted_module_checkpoints.is_empty());
        assert!(
            persisted_module_checkpoints
                .iter()
                .all(|checkpoint| checkpoint.get("snapshot").is_none())
        );
        let sources = serde_json::from_slice::<StoredSourceTexts>(&sources_payload)
            .expect("parse source snapshots");
        assert_eq!(
            sources.executed_files[&Utf8PathBuf::from("main.bbl")],
            bibliography_source
        );
        for kind in [VmModuleCheckpointKind::Enter, VmModuleCheckpointKind::Exit] {
            assert!(sources.module_checkpoints.iter().any(|checkpoint| {
                checkpoint.kind == kind && checkpoint.module_path == Utf8PathBuf::from("main.bbl")
            }));
        }
    }

    #[tokio::test]
    async fn internal_compiler_executes_explicit_bibliography_input_in_vm() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        let bibliography_source = concat!(
            r"\begin{thebibliography}{1}",
            r"\iffalse\bibitem{wrong}Wrong entry.\fi",
            r"\bibitem{alpha}Executed entry.",
            r"\end{thebibliography}",
        );
        fs::write(
            root.join("main.tex"),
            r"\begin{document}\iffalse\input{refs.bbl}\fi\input{refs.bbl}\end{document}",
        )
        .expect("main tex");
        fs::write(root.join("refs.bbl"), bibliography_source).expect("refs bbl");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let outcome = CompilerDriver::new(Some("internal".to_string()), Vec::new())
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.tex"), Utf8PathBuf::from("refs.bbl")],
            })
            .await
            .expect("internal compile");

        let events = serde_json::from_slice::<RenderEventStream>(
            &fs::read(build_root.join("rev-1/render-ir/events.json")).expect("read render events"),
        )
        .expect("parse render events");
        let bibliography_items = events
            .events
            .iter()
            .filter_map(|event| match &event.event {
                RenderEvent::BibliographyItem(item) => Some((item, &event.meta)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(bibliography_items.len(), 1, "{:#?}", events.events);
        assert_eq!(bibliography_items[0].0.key, "alpha");
        assert_eq!(bibliography_items[0].0.text, "Executed entry.");
        assert_eq!(bibliography_items[0].1.producer, EventProducer::Primitive);
        assert_eq!(bibliography_items[0].1.confidence, SemanticConfidence::High);
        assert!(matches!(
            &bibliography_items[0].1.source.primary,
            ProvenanceSpan::File(span) if span.path == Utf8PathBuf::from("refs.bbl")
        ));
        assert!(
            outcome
                .dep_trace
                .inputs
                .contains(&Utf8PathBuf::from("refs.bbl"))
        );

        let sources = serde_json::from_slice::<StoredSourceTexts>(
            &fs::read(build_root.join("rev-1/sources.json")).expect("read source snapshots"),
        )
        .expect("parse source snapshots");
        assert_eq!(
            sources.executed_files[&Utf8PathBuf::from("refs.bbl")],
            bibliography_source
        );
    }

    #[tokio::test]
    async fn internal_compiler_executes_single_stem_bibliography_in_vm() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        let bibliography_source = concat!(
            r"\begin{thebibliography}{1}",
            r"\iffalse\bibitem{wrong}Wrong entry.\fi",
            r"\bibitem{alpha}Executed entry.",
            r"\end{thebibliography}",
        );
        fs::write(
            root.join("main.tex"),
            r"\begin{document}Before.\bibliography{refs}After.\end{document}",
        )
        .expect("main tex");
        fs::write(root.join("refs.bbl"), bibliography_source).expect("refs bbl");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let outcome = CompilerDriver::new(Some("internal".to_string()), Vec::new())
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.tex"), Utf8PathBuf::from("refs.bbl")],
            })
            .await
            .expect("internal compile");

        let events = serde_json::from_slice::<RenderEventStream>(
            &fs::read(build_root.join("rev-1/render-ir/events.json")).expect("read render events"),
        )
        .expect("parse render events");
        let bibliography_items = events
            .events
            .iter()
            .filter_map(|event| match &event.event {
                RenderEvent::BibliographyItem(item) => Some((item, &event.meta)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(bibliography_items.len(), 1, "{:#?}", events.events);
        assert_eq!(bibliography_items[0].0.key, "alpha");
        assert_eq!(bibliography_items[0].0.text, "Executed entry.");
        assert_eq!(bibliography_items[0].1.producer, EventProducer::Primitive);
        assert_eq!(bibliography_items[0].1.confidence, SemanticConfidence::High);
        assert!(matches!(
            &bibliography_items[0].1.source.primary,
            ProvenanceSpan::File(span) if span.path == Utf8PathBuf::from("refs.bbl")
        ));
        assert!(
            outcome
                .dep_trace
                .inputs
                .contains(&Utf8PathBuf::from("refs.bbl"))
        );

        let sources = serde_json::from_slice::<StoredSourceTexts>(
            &fs::read(build_root.join("rev-1/sources.json")).expect("read source snapshots"),
        )
        .expect("parse source snapshots");
        assert_eq!(
            sources.executed_files[&Utf8PathBuf::from("refs.bbl")],
            bibliography_source
        );
        assert!(
            sources.executed_files[&Utf8PathBuf::from("main.tex")].contains(r"\input{refs.bbl}")
        );
    }

    #[tokio::test]
    async fn internal_compiler_executes_split_bibliography_sources_in_vm() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        let first_source = concat!(
            r"\begin{thebibliography}{2}",
            r"\iffalse Hidden prelude.\fi",
            r"\bibitem{alpha}Alpha entry.",
        );
        let second_source = r"\bibitem{beta}Beta entry.\end{thebibliography}";
        fs::write(
            root.join("main.tex"),
            r"\begin{document}\bibliography{refs-a,refs-b}\end{document}",
        )
        .expect("main tex");
        fs::write(root.join("refs-a.bbl"), first_source).expect("first bbl");
        fs::write(root.join("refs-b.bbl"), second_source).expect("second bbl");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        CompilerDriver::new(Some("internal".to_string()), Vec::new())
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![
                    Utf8PathBuf::from("main.tex"),
                    Utf8PathBuf::from("refs-a.bbl"),
                    Utf8PathBuf::from("refs-b.bbl"),
                ],
            })
            .await
            .expect("internal compile");

        let events = serde_json::from_slice::<RenderEventStream>(
            &fs::read(build_root.join("rev-1/render-ir/events.json")).expect("read render events"),
        )
        .expect("parse render events");
        let bibliography_items = events
            .events
            .iter()
            .filter_map(|event| match &event.event {
                RenderEvent::BibliographyItem(item) => Some((item, &event.meta)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(bibliography_items.len(), 2, "{:#?}", events.events);
        assert_eq!(
            bibliography_items
                .iter()
                .map(|(item, _)| item.key.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "beta"]
        );
        assert_eq!(
            bibliography_items
                .iter()
                .map(|(item, _)| item.text.as_str())
                .collect::<Vec<_>>(),
            ["Alpha entry.", "Beta entry."]
        );
        for ((_, meta), path) in bibliography_items.iter().zip(["refs-a.bbl", "refs-b.bbl"]) {
            assert_eq!(meta.producer, EventProducer::Primitive);
            assert_eq!(meta.confidence, SemanticConfidence::High);
            assert!(matches!(
                &meta.source.primary,
                ProvenanceSpan::File(span) if span.path == Utf8PathBuf::from(path)
            ));
        }

        let document = serde_json::from_slice::<DocumentIr>(
            &fs::read(build_root.join("rev-1/render-ir/document-ir.json"))
                .expect("read document IR"),
        )
        .expect("parse document IR");
        let bibliography = document
            .blocks
            .iter()
            .find_map(|block| match block {
                IrBlock::Bibliography(bibliography) => Some(bibliography),
                _ => None,
            })
            .expect("bibliography block");
        assert_eq!(
            bibliography
                .items
                .iter()
                .map(|item| item.label.as_deref())
                .collect::<Vec<_>>(),
            [Some("1"), Some("2")]
        );
        assert!(!document.extracted_text().contains("Hidden prelude."));

        let sources = serde_json::from_slice::<StoredSourceTexts>(
            &fs::read(build_root.join("rev-1/sources.json")).expect("read source snapshots"),
        )
        .expect("parse source snapshots");
        assert_eq!(
            sources.executed_files[&Utf8PathBuf::from("refs-a.bbl")],
            first_source
        );
        assert_eq!(
            sources.executed_files[&Utf8PathBuf::from("refs-b.bbl")],
            second_source
        );
    }

    #[tokio::test]
    async fn internal_compiler_rebuilds_late_independent_bibliography_changes() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        let filler = "independent bibliography replay filler ".repeat(220);
        fs::write(
            root.join("main.tex"),
            format!(
                r"\begin{{document}}Cite \cite{{beta}}.{filler}\bibliography{{refs-a,refs-b}}\end{{document}}"
            ),
        )
        .expect("main tex");
        fs::write(
            root.join("refs-a.bbl"),
            r"\begin{thebibliography}{1}\bibitem{alpha}Alpha entry.\end{thebibliography}",
        )
        .expect("first bbl");
        fs::write(
            root.join("refs-b.bbl"),
            r"\begin{thebibliography}{1}\bibitem{beta}Beta entry.\end{thebibliography}",
        )
        .expect("second bbl");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let driver = CompilerDriver::new(Some("internal".to_string()), Vec::new());
        let first = driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest: manifest.clone(),
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![
                    Utf8PathBuf::from("main.tex"),
                    Utf8PathBuf::from("refs-a.bbl"),
                    Utf8PathBuf::from("refs-b.bbl"),
                ],
            })
            .await
            .expect("first internal compile");
        assert!(
            first.page_metadata.len() >= 2,
            "fixture should place the bibliographies after a page boundary"
        );

        let document = serde_json::from_slice::<DocumentIr>(
            &fs::read(build_root.join("rev-1/render-ir/document-ir.json"))
                .expect("read document IR"),
        )
        .expect("parse document IR");
        let bibliography_blocks = document
            .blocks
            .iter()
            .filter_map(|block| match block {
                IrBlock::Bibliography(bibliography) => Some(bibliography),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(bibliography_blocks.len(), 2);
        assert_eq!(
            bibliography_blocks
                .iter()
                .flat_map(|bibliography| &bibliography.items)
                .map(|item| (item.label.as_deref(), item.content.as_str()))
                .collect::<Vec<_>>(),
            [(Some("1"), "Alpha entry."), (Some("2"), "Beta entry.")]
        );
        let first_output =
            fs::read_to_string(build_root.join("rev-1/output.txt")).expect("first output");
        assert!(first_output.contains("[2]"), "{first_output}");

        fs::write(
            root.join("refs-b.bbl"),
            r"\begin{thebibliography}{1}\bibitem{beta}Beta revised entry.\end{thebibliography}",
        )
        .expect("revise second bbl");
        let second = driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 2,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("refs-b.bbl")],
            })
            .await
            .expect("second internal compile");

        assert_eq!(second.reused_checkpoint_id, None);
        let build_meta = serde_json::from_slice::<BuildMeta>(
            &fs::read(build_root.join("rev-2/build-meta.json")).expect("read build meta"),
        )
        .expect("parse build meta");
        assert_eq!(build_meta.start_checkpoint_id, None);
        assert_eq!(build_meta.start_page_index, 0);
        assert!(build_meta.semantic_fixpoint_reached);
        assert!(!build_meta.semantic_aux_backdated);
        assert_eq!(
            build_meta.checkpoint_writer_policy,
            SnapshotWritePolicyObservation::LegacyOnly
        );
        assert!(build_meta.checkpoint_attachment_counts.legacy > 0);
        assert_eq!(build_meta.checkpoint_attachment_counts.versioned, 0);
        assert_eq!(
            build_meta.checkpoint_suppression_counts,
            CheckpointSuppressionCounts::default()
        );

        let events = serde_json::from_slice::<RenderEventStream>(
            &fs::read(build_root.join("rev-2/render-ir/events.json")).expect("read render events"),
        )
        .expect("parse render events");
        assert_eq!(
            events
                .events
                .iter()
                .filter_map(|event| match &event.event {
                    RenderEvent::BibliographyItem(item) => {
                        Some((item.key.as_str(), item.text.as_str()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>(),
            [("alpha", "Alpha entry."), ("beta", "Beta revised entry.")]
        );
    }

    #[tokio::test]
    async fn internal_compiler_replays_semantically_equal_jobname_bibliography_edit() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        let filler = "jobname bibliography replay filler ".repeat(220);
        fs::write(
            root.join("main.tex"),
            format!(
                r"\begin{{document}}Cite \cite{{alpha}}.\section{{Intro}}{filler}\bibliography{{refs}}\end{{document}}"
            ),
        )
        .expect("main tex");
        fs::write(
            root.join("main.bbl"),
            concat!(
                "\\begin{thebibliography}{1}\n",
                "\\bibitem{alpha} Alpha entry.\n",
                "\\end{thebibliography}\n",
            ),
        )
        .expect("main bbl");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let driver = CompilerDriver::new(Some("internal".to_string()), Vec::new());
        let first = driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest: manifest.clone(),
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.tex"), Utf8PathBuf::from("main.bbl")],
            })
            .await
            .expect("first internal compile");
        assert!(
            first.page_metadata.len() >= 2,
            "fixture should place the bibliography after a page boundary"
        );
        let first_bundle =
            load_checkpoint_bundle(&build_root.join("rev-1/checkpoints.json")).expect("bundle");
        let bibliography_checkpoint = first_bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.module_path.as_deref() == Some(Utf8Path::new("main.bbl"))
            })
            .expect("main.bbl input boundary");
        let expected_checkpoint_id = bibliography_checkpoint.meta.checkpoint_id.clone();
        let expected_page_index = bibliography_checkpoint.meta.page_index_after;

        fs::write(
            root.join("main.bbl"),
            concat!(
                "\\begin{thebibliography}{1}\n",
                "\\bibitem{alpha} Alpha   entry.\n",
                "\\end{thebibliography}\n",
            ),
        )
        .expect("rewrite main bbl");
        let second = driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 2,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.bbl")],
            })
            .await
            .expect("second internal compile");

        assert_eq!(
            second.reused_checkpoint_id.as_deref(),
            Some(expected_checkpoint_id.as_str())
        );
        assert!(second.page_patches.is_empty());
        let tail = second.unchanged_tail.as_ref().expect("unchanged tail");
        assert_eq!(tail.previous_page_start, 0);
        assert_eq!(tail.current_page_start, 0);
        assert_eq!(tail.page_count, first.page_metadata.len());
        let build_meta = serde_json::from_slice::<BuildMeta>(
            &fs::read(build_root.join("rev-2/build-meta.json")).expect("read build meta"),
        )
        .expect("parse build meta");
        assert_eq!(
            build_meta.start_checkpoint_id.as_deref(),
            Some(expected_checkpoint_id.as_str())
        );
        assert_eq!(build_meta.start_page_index, expected_page_index);
        assert_eq!(build_meta.rebuilt_page_count, 0);
        assert_eq!(build_meta.reused_page_count, build_meta.page_count);
        assert!(build_meta.semantic_aux_backdated);
    }

    #[tokio::test]
    async fn internal_compiler_rebuilds_jobname_bibliography_when_item_order_changes() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("main.tex"),
            r"\begin{document}Cite \cite{alpha}.\bibliography{refs}\end{document}",
        )
        .expect("main tex");
        fs::write(
            root.join("main.bbl"),
            concat!(
                "\\begin{thebibliography}{2}\n",
                "\\bibitem{alpha} Alpha entry.\n",
                "\\bibitem{beta} Beta entry.\n",
                "\\end{thebibliography}\n",
            ),
        )
        .expect("main bbl");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let driver = CompilerDriver::new(Some("internal".to_string()), Vec::new());
        driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest: manifest.clone(),
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.tex"), Utf8PathBuf::from("main.bbl")],
            })
            .await
            .expect("first internal compile");
        let first_output =
            fs::read_to_string(build_root.join("rev-1/output.txt")).expect("first output");
        assert!(first_output.contains("[1]"), "{first_output}");

        fs::write(
            root.join("main.bbl"),
            concat!(
                "\\begin{thebibliography}{2}\n",
                "\\bibitem{beta} Beta entry.\n",
                "\\bibitem{alpha} Alpha entry.\n",
                "\\end{thebibliography}\n",
            ),
        )
        .expect("reorder main bbl");
        let second = driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 2,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.bbl")],
            })
            .await
            .expect("second internal compile");

        assert_eq!(second.reused_checkpoint_id, None);
        let second_output =
            fs::read_to_string(build_root.join("rev-2/output.txt")).expect("second output");
        assert!(second_output.contains("[2]"), "{second_output}");
        let build_meta = serde_json::from_slice::<BuildMeta>(
            &fs::read(build_root.join("rev-2/build-meta.json")).expect("read build meta"),
        )
        .expect("parse build meta");
        assert_eq!(build_meta.start_checkpoint_id, None);
        assert_eq!(build_meta.start_page_index, 0);
        assert!(build_meta.semantic_fixpoint_reached);
        assert!(!build_meta.semantic_aux_backdated);
    }

    #[tokio::test]
    async fn internal_compiler_uses_toplevel_jobname_bibliography_from_included_file() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(
            root.join("main.tex"),
            r"\begin{document}\input{sections/body}\end{document}",
        )
        .expect("main tex");
        fs::write(
            root.join("sections/body.tex"),
            r"Before.\bibliography{refs}After.",
        )
        .expect("body tex");
        fs::write(
            root.join("main.bbl"),
            r"\begin{thebibliography}{1}\bibitem{alpha}Included entry.\end{thebibliography}",
        )
        .expect("main bbl");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        CompilerDriver::new(Some("internal".to_string()), Vec::new())
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![
                    Utf8PathBuf::from("main.tex"),
                    Utf8PathBuf::from("sections/body.tex"),
                    Utf8PathBuf::from("main.bbl"),
                ],
            })
            .await
            .expect("internal compile");

        let events = serde_json::from_slice::<RenderEventStream>(
            &fs::read(build_root.join("rev-1/render-ir/events.json")).expect("read render events"),
        )
        .expect("parse render events");
        assert!(events.events.iter().any(|event| {
            matches!(
                (&event.event, &event.meta.source.primary),
                (RenderEvent::BibliographyItem(item), ProvenanceSpan::File(span))
                    if item.key == "alpha"
                        && item.text == "Included entry."
                        && span.path == Utf8PathBuf::from("main.bbl")
            )
        }));
        let sources = serde_json::from_slice::<StoredSourceTexts>(
            &fs::read(build_root.join("rev-1/sources.json")).expect("read source snapshots"),
        )
        .expect("parse source snapshots");
        assert!(sources.module_checkpoints.iter().any(|checkpoint| {
            checkpoint.kind == VmModuleCheckpointKind::Enter
                && checkpoint.module_path == Utf8PathBuf::from("main.bbl")
                && checkpoint.resume_path.as_deref() == Some(Utf8Path::new("sections/body.tex"))
        }));
    }

    #[tokio::test]
    async fn internal_compiler_keeps_undefined_commands_as_warnings() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("main.tex"),
            r"\begin{document}Before \unknownformat{Visible} and \unknownformat{again} after.\end{document}",
        )
        .expect("main tex");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let outcome = CompilerDriver::new(Some("internal".to_string()), Vec::new())
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root,
                changed_files: vec![Utf8PathBuf::from("main.tex")],
            })
            .await
            .expect("internal compile");

        assert!(outcome.pdf_path.is_file());
        assert_eq!(
            outcome
                .diagnostics
                .iter()
                .filter(|diagnostic| {
                    diagnostic.level == DiagnosticLevel::Warning
                        && diagnostic.message == "unknownformat"
                })
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn internal_compiler_surfaces_missing_graphic_as_warning() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("main.tex"),
            r"\begin{document}\iffalse\includegraphics{figures/hidden.png}\fi\includegraphics{figures/missing.png}\includegraphics{figures/missing.png}\end{document}",
        )
        .expect("main tex");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let outcome = CompilerDriver::new(Some("internal".to_string()), Vec::new())
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root,
                changed_files: vec![Utf8PathBuf::from("main.tex")],
            })
            .await
            .expect("internal compile");

        let diagnostics = outcome
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.message == "missing graphic asset figures/missing.png")
            .collect::<Vec<_>>();
        assert_eq!(diagnostics.len(), 1, "{:#?}", outcome.diagnostics);
        assert_eq!(diagnostics[0].level, DiagnosticLevel::Warning);
        assert_eq!(diagnostics[0].file.as_deref(), Some("main.tex"));
        assert_eq!(diagnostics[0].line, None);
        assert!(
            outcome
                .dep_trace
                .inputs
                .contains(&Utf8PathBuf::from("figures/missing.png")),
            "missing graphic path must remain tracked so creating the asset invalidates the build"
        );
        assert!(
            !outcome
                .dep_trace
                .inputs
                .contains(&Utf8PathBuf::from("figures/hidden.png")),
            "unexecuted graphic paths must not become build dependencies"
        );
    }

    #[tokio::test]
    async fn internal_compiler_surfaces_unconvertible_eps_as_warning() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::create_dir_all(root.join("figures")).expect("figures dir");
        fs::write(
            root.join("main.tex"),
            r"\begin{document}\includegraphics{figures/vector.eps}\includegraphics{figures/vector.eps}\end{document}",
        )
        .expect("main tex");
        fs::write(
            root.join("figures/vector.eps"),
            b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 144 72\nthis is not valid postscript\n",
        )
        .expect("invalid eps");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let outcome = CompilerDriver::new(Some("internal".to_string()), Vec::new())
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root,
                changed_files: vec![Utf8PathBuf::from("main.tex")],
            })
            .await
            .expect("internal compile");

        let diagnostics = outcome
            .diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic.message == "unsupported graphic asset format eps: figures/vector.eps"
            })
            .collect::<Vec<_>>();
        assert_eq!(diagnostics.len(), 1, "{:#?}", outcome.diagnostics);
        assert_eq!(diagnostics[0].level, DiagnosticLevel::Warning);
        assert_eq!(diagnostics[0].file.as_deref(), Some("main.tex"));
        assert_eq!(diagnostics[0].line, None);
    }

    #[tokio::test]
    async fn internal_compiler_reuses_prepared_assets_without_checkpoint_coupling() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::create_dir_all(root.join("figures")).expect("figures dir");
        fs::write(
            root.join("main.tex"),
            r"\begin{document}\includegraphics{figures/vector.svg}\end{document}",
        )
        .expect("main tex");
        fs::write(
            root.join("figures/vector.svg"),
            br#"<svg width="2in" height="1in" viewBox="0 0 200 100"><text x="10" y="30">PersistentVector</text></svg>"#,
        )
        .expect("vector svg");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let driver = CompilerDriver::new(Some("internal".to_string()), Vec::new());
        driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest: manifest.clone(),
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![
                    Utf8PathBuf::from("main.tex"),
                    Utf8PathBuf::from("figures/vector.svg"),
                ],
            })
            .await
            .expect("first internal compile");
        let first_stats = serde_json::from_slice::<PreparedAssetCacheStats>(
            &fs::read(build_root.join("rev-1/render-ir/prepared-asset-cache.json"))
                .expect("first cache stats"),
        )
        .expect("parse first cache stats");
        assert_eq!(first_stats.hits, 0);
        assert_eq!(first_stats.misses, 1);
        assert_eq!(first_stats.writes, 1);

        driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 2,
                build_root: build_root.clone(),
                changed_files: Vec::new(),
            })
            .await
            .expect("second internal compile");
        let second_stats = serde_json::from_slice::<PreparedAssetCacheStats>(
            &fs::read(build_root.join("rev-2/render-ir/prepared-asset-cache.json"))
                .expect("second cache stats"),
        )
        .expect("parse second cache stats");
        assert_eq!(second_stats.hits, 1);
        assert_eq!(second_stats.misses, 0);
        assert_eq!(second_stats.writes, 0);
        assert!(build_root.join("render-asset-cache/v2/lookups").exists());
        assert!(
            build_root
                .join("render-asset-cache/v2/objects/blake3")
                .exists()
        );

        let checkpoints = serde_json::to_string(
            &load_checkpoint_bundle(&build_root.join("rev-2/checkpoints.json"))
                .expect("load second checkpoints"),
        )
        .expect("serialize second checkpoints");
        assert!(!checkpoints.contains("PersistentVector"));
        assert!(!checkpoints.contains("materialized_assets"));
        assert!(!checkpoints.contains("prepared_asset_cache"));
    }

    #[tokio::test]
    async fn internal_compiler_reuses_renderer_pages_separately_from_execution_metadata() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("main.tex"),
            r"\title{A Paper}\begin{document}\maketitle\section{Intro}Hello.\end{document}",
        )
        .expect("main tex");

        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let driver = CompilerDriver::new(Some("internal".to_string()), Vec::new());
        let first = driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest: manifest.clone(),
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 1,
                build_root: build_root.clone(),
                changed_files: vec![Utf8PathBuf::from("main.tex")],
            })
            .await
            .expect("first internal compile");
        let second = driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest,
                toplevel: Utf8PathBuf::from("main.tex"),
                rev: 2,
                build_root: build_root.clone(),
                changed_files: Vec::new(),
            })
            .await
            .expect("second internal compile");

        assert_eq!(first.page_artifacts.len(), second.page_artifacts.len());
        assert!(second.page_patches.is_empty());
        assert!(second.page_artifacts.iter().all(|artifact| {
            artifact.pdf_url.contains("/artifacts/rev/1/pages/")
                && artifact
                    .svg_url
                    .as_deref()
                    .is_some_and(|url| url.contains("/artifacts/rev/1/pages/"))
        }));
        let renderer_metadata = serde_json::from_slice::<Vec<PageArtifactMeta>>(
            &fs::read(build_root.join("rev-2/page-metadata.json"))
                .expect("read second renderer metadata"),
        )
        .expect("parse second renderer metadata");
        let execution_metadata = serde_json::from_slice::<Vec<PageArtifactMeta>>(
            &fs::read(build_root.join("rev-2/execution-page-metadata.json"))
                .expect("read second execution metadata"),
        )
        .expect("parse second execution metadata");
        let build_meta = serde_json::from_slice::<BuildMeta>(
            &fs::read(build_root.join("rev-2/build-meta.json")).expect("read build metadata"),
        )
        .expect("parse build metadata");
        assert_eq!(renderer_metadata, second.renderer_page_metadata);
        assert_eq!(execution_metadata, second.page_metadata);
        assert!(
            renderer_metadata
                .iter()
                .all(|page| { page.pdf_artifact_path.as_str().starts_with("rev-1/pages/") })
        );
        assert!(
            execution_metadata
                .iter()
                .all(|page| page.pdf_artifact_path.as_str().is_empty())
        );
        assert_eq!(build_meta.page_count, execution_metadata.len());
        assert_eq!(build_meta.execution_page_count, execution_metadata.len());
        assert_eq!(build_meta.renderer_page_count, renderer_metadata.len());
        assert_eq!(
            build_meta.renderer_reused_page_count,
            renderer_metadata.len()
        );
        assert_eq!(build_meta.renderer_rebuilt_page_count, 0);
    }

    #[tokio::test]
    async fn artifact_lifetime_reuses_the_original_owner_across_restarted_compilers() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        let build_root = root.join(".latexd/build");
        let mut original_tail = None;
        for rev in 1..=20 {
            let word = ["Alpha", "Bravo", "Delta", "Gamma"][(rev as usize - 1) % 4];
            fs::write(
                root.join("main.tex"),
                format!(r"\begin{{document}}{word}\newpage Stable tail.\end{{document}}"),
            )
            .expect("main tex");
            // Each driver starts without memory caches and must recover ownership
            // from the previous revision's persisted metadata.
            let outcome = CompilerDriver::new(Some("internal".to_string()), Vec::new())
                .compile(CompileRequest {
                    root: root.clone(),
                    manifest: tex_world::ProjectManifest::discover(&root).expect("manifest"),
                    toplevel: Utf8PathBuf::from("main.tex"),
                    rev,
                    build_root: build_root.clone(),
                    changed_files: vec![Utf8PathBuf::from("main.tex")],
                })
                .await
                .expect("internal compile");
            crate::prune_old_build_revisions(&build_root, rev).await;
            assert_eq!(outcome.renderer_page_metadata.len(), 2);
            let tail = &outcome.renderer_page_metadata[1];
            let expected_path = original_tail.get_or_insert_with(|| tail.pdf_artifact_path.clone());
            assert_eq!(&tail.pdf_artifact_path, expected_path, "revision {rev}");
            assert!(build_root.join(expected_path.as_path()).is_file());
            assert!(
                build_root
                    .join(expected_path.with_extension("svg"))
                    .is_file()
            );
            let artifact = &outcome.page_artifacts[1];
            assert!(artifact.pdf_url.contains("/artifacts/rev/1/pages/"));
            assert!(
                artifact
                    .svg_url
                    .as_ref()
                    .expect("svg URL")
                    .contains("/artifacts/rev/1/pages/")
            );
            if rev > 1 {
                assert!(
                    !build_root
                        .join(format!("rev-{rev}/pages/{}.pdf", tail.page_id))
                        .exists()
                );
            }
        }
    }

    #[tokio::test]
    async fn artifact_lifetime_regenerates_pages_when_pdf_or_svg_is_missing() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("main.tex"),
            r"\begin{document}Stable.\end{document}",
        )
        .expect("main tex");
        let build_root = root.join(".latexd/build");
        let manifest = tex_world::ProjectManifest::discover(&root).expect("manifest");
        let driver = CompilerDriver::new(Some("internal".to_string()), Vec::new());
        for rev in 1..=4 {
            let outcome = driver
                .compile(CompileRequest {
                    root: root.clone(),
                    manifest: manifest.clone(),
                    toplevel: Utf8PathBuf::from("main.tex"),
                    rev,
                    build_root: build_root.clone(),
                    changed_files: Vec::new(),
                })
                .await
                .expect("internal compile");
            let page = &outcome.renderer_page_metadata[0];
            let owner_rev = if rev == 4 { 3 } else { rev };
            assert_eq!(
                page.pdf_artifact_path,
                Utf8PathBuf::from(format!("rev-{owner_rev}/pages/{}.pdf", page.page_id))
            );
            let pdf_path = build_root.join(&page.pdf_artifact_path);
            let svg_path = pdf_path.with_extension("svg");
            assert!(pdf_path.is_file());
            assert!(svg_path.is_file());
            if rev == 1 {
                fs::remove_file(svg_path).expect("remove cached SVG");
            } else if rev == 2 {
                fs::remove_file(pdf_path).expect("remove cached PDF");
            }
        }
    }

    #[test]
    fn parses_makefile_depfile_with_continuations() {
        let trace = parse_depfile(
            Utf8Path::new("/tmp/project"),
            "out.pdf: main.tex sections/intro.tex \\\n figures/plot.pdf\n",
        );

        assert_eq!(
            trace,
            DepTrace::from_inputs([
                "figures/plot.pdf".into(),
                "main.tex".into(),
                "sections/intro.tex".into(),
            ])
        );
    }

    #[test]
    fn parses_latex_recorder_input_lines() {
        let trace = parse_fls(
            Utf8Path::new("/tmp/project"),
            "PWD /tmp/project\nINPUT /tmp/project/main.tex\nINPUT /tmp/project/figures/plot.pdf\nOUTPUT /tmp/project/main.pdf\n",
        );

        assert_eq!(
            trace,
            DepTrace::from_inputs(["figures/plot.pdf".into(), "main.tex".into()])
        );
    }

    #[test]
    fn changed_offset_stops_at_first_divergent_byte() {
        assert_eq!(earliest_changed_offset("abcdef", "abcXYZ"), 3);
        assert_eq!(earliest_changed_offset("abc", "abc123"), 3);
    }

    #[test]
    fn shifted_shipout_source_offset_rebases_forward_after_insert() {
        assert_eq!(
            shift_shipout_source_offset(Some("hello world"), "hello brave world", 11, 0),
            17
        );
    }

    #[test]
    fn shifted_shipout_source_offset_respects_current_page_floor() {
        assert_eq!(
            shift_shipout_source_offset(Some("hello world"), "hello brave world", 6, 12),
            12
        );
    }

    #[test]
    fn shifted_shipout_source_offset_ignores_length_delta_after_offset() {
        assert_eq!(
            shift_shipout_source_offset(Some("abcdefghij"), "abXdefghijZZ", 6, 0),
            6
        );
        assert_eq!(
            shift_shipout_source_offset(Some("abcdefghij"), "abXdefghijZZ", 10, 0),
            12
        );
    }

    #[test]
    fn rebased_shipout_path_offset_prefers_page_floor_delta_over_full_file_delta() {
        assert_eq!(
            rebase_shipout_path_offset(Some("12AA34ZZ"), "12XXAA34ZZTT", 6, 4, 6),
            8
        );
    }

    #[test]
    fn rebased_shipout_checkpoint_prefers_exact_trace_slice_match() {
        let path = Utf8PathBuf::from("sections/tail.tex");
        let mut checkpoint = ProjectReplayCheckpoint {
            output_offset_utf8: 0,
            snapshot: compile_format_snapshot(&mut ControlSequenceInterner::new(), r"\def\fmt{p}"),
            resume_path: path.clone(),
            source_offset_utf8: 6,
            continuation_stack: vec![VmReplayFrame {
                path: path.clone(),
                source_offset_utf8: 5,
            }],
            render_event_prefix: Default::default(),
        };

        rebase_reused_shipout_checkpoint(
            &BTreeMap::from([(path.clone(), "AAtraceZZ".to_string())]),
            &[StoredModuleTrace {
                path: path.clone(),
                source_start_utf8: 2,
                source_end_utf8: 7,
                output_start_utf8: 0,
                output_end_utf8: 5,
            }],
            &[],
            &BTreeMap::from([(path.clone(), "XXAAtraceYYZZWW".to_string())]),
            &[PageArtifactMeta {
                page_id: "prev-p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-prev".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 5,
                pdf_artifact_path: Utf8PathBuf::from("rev-1/pages/prev-p0.pdf"),
                source_spans: vec![],
            }],
            0,
            &[ProjectPageMeta {
                page_id: "curr-p0".to_string(),
                index: 0,
                content_hash: "hash-curr".to_string(),
                line_count: 1,
                width_pt: 612.0,
                height_pt: 792.0,
                text_span: TextSpan {
                    start_utf8: 0,
                    end_utf8: 5,
                },
                source_spans: vec![],
                sync_spans: vec![],
            }],
            0,
            &mut checkpoint,
        );

        assert_eq!(checkpoint.source_offset_utf8, 8);
        assert_eq!(checkpoint.continuation_stack[0].source_offset_utf8, 7);
    }

    #[test]
    fn rebased_shipout_checkpoint_prefers_exact_checkpoint_interval_match() {
        let path = Utf8PathBuf::from("sections/body.tex");
        let mut checkpoint = ProjectReplayCheckpoint {
            output_offset_utf8: 0,
            snapshot: compile_format_snapshot(&mut ControlSequenceInterner::new(), r"\def\fmt{p}"),
            resume_path: path.clone(),
            source_offset_utf8: 7,
            continuation_stack: vec![VmReplayFrame {
                path: path.clone(),
                source_offset_utf8: 6,
            }],
            render_event_prefix: Default::default(),
        };

        rebase_reused_shipout_checkpoint(
            &BTreeMap::from([(path.clone(), "AAsegmentZZ".to_string())]),
            &[],
            &[
                StoredModuleCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: path.clone(),
                    resume_path: Some(path.clone()),
                    source_offset_utf8: 2,
                    continuation_stack: vec![],
                    output_start_utf8: 0,
                },
                StoredModuleCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: path.clone(),
                    resume_path: Some(path.clone()),
                    source_offset_utf8: 9,
                    continuation_stack: vec![],
                    output_start_utf8: 7,
                },
            ],
            &BTreeMap::from([(path.clone(), "XXAAsegmentYYZZ".to_string())]),
            &[PageArtifactMeta {
                page_id: "prev-p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-prev".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 5,
                pdf_artifact_path: Utf8PathBuf::from("rev-1/pages/prev-p0.pdf"),
                source_spans: vec![],
            }],
            0,
            &[ProjectPageMeta {
                page_id: "curr-p0".to_string(),
                index: 0,
                content_hash: "hash-curr".to_string(),
                line_count: 1,
                width_pt: 612.0,
                height_pt: 792.0,
                text_span: TextSpan {
                    start_utf8: 0,
                    end_utf8: 5,
                },
                source_spans: vec![],
                sync_spans: vec![],
            }],
            0,
            &mut checkpoint,
        );

        assert_eq!(checkpoint.source_offset_utf8, 9);
        assert_eq!(checkpoint.continuation_stack[0].source_offset_utf8, 8);
    }

    #[test]
    fn rebased_shipout_checkpoint_updates_resume_path_and_continuation_stack() {
        let mut checkpoint = ProjectReplayCheckpoint {
            output_offset_utf8: 0,
            snapshot: compile_format_snapshot(&mut ControlSequenceInterner::new(), r"\def\fmt{p}"),
            resume_path: Utf8PathBuf::from("sections/tail.tex"),
            source_offset_utf8: 6,
            continuation_stack: vec![VmReplayFrame {
                path: Utf8PathBuf::from("main.tex"),
                source_offset_utf8: 6,
            }],
            render_event_prefix: Default::default(),
        };

        rebase_reused_shipout_checkpoint(
            &BTreeMap::from([
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "12AA34ZZ".to_string(),
                ),
                (Utf8PathBuf::from("main.tex"), "12AA34ZZ".to_string()),
            ]),
            &[],
            &[],
            &BTreeMap::from([
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "12XXAA34ZZTT".to_string(),
                ),
                (Utf8PathBuf::from("main.tex"), "12XXAA34ZZTT".to_string()),
            ]),
            &[PageArtifactMeta {
                page_id: "prev-p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-prev".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 10,
                pdf_artifact_path: Utf8PathBuf::from("rev-1/pages/prev-p0.pdf"),
                source_spans: vec![
                    ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 4,
                    },
                    ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 4,
                    },
                ],
            }],
            0,
            &[ProjectPageMeta {
                page_id: "p0".to_string(),
                index: 0,
                width_pt: 612.0,
                height_pt: 792.0,
                content_hash: "hash-0".to_string(),
                text_span: TextSpan {
                    start_utf8: 0,
                    end_utf8: 10,
                },
                line_count: 1,
                source_spans: vec![
                    tex_bootstrap::ProjectSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 6,
                    },
                    tex_bootstrap::ProjectSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 6,
                    },
                ],
                sync_spans: vec![],
            }],
            0,
            &mut checkpoint,
        );

        assert_eq!(checkpoint.source_offset_utf8, 8);
        assert_eq!(checkpoint.continuation_stack[0].source_offset_utf8, 8);
    }

    #[test]
    fn replay_checkpoint_from_stored_preserves_shipout_resume_metadata() {
        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let shipout_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{ship}");
        let bundle = build_checkpoint_bundle_with_shipouts(
            7,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[ShipoutCheckpoint {
                snapshot: shipout_snapshot.clone(),
                source_offset_utf8: 27,
                resume_path: Some(Utf8PathBuf::from("sections/tail.tex")),
                continuation_stack: vec![VmReplayFrame {
                    path: Utf8PathBuf::from("main.tex"),
                    source_offset_utf8: 44,
                }],
            }],
            &[],
        )
        .expect("bundle");

        let replay =
            replay_checkpoint_from_stored(&bundle.checkpoints[1], Utf8Path::new("main.tex"))
                .expect("replay checkpoint");
        assert_eq!(replay.resume_path, Utf8PathBuf::from("sections/tail.tex"));
        assert_eq!(replay.source_offset_utf8, 27);
        assert_eq!(
            replay.continuation_stack,
            vec![VmReplayFrame {
                path: Utf8PathBuf::from("main.tex"),
                source_offset_utf8: 44,
            }]
        );
    }

    #[test]
    fn production_replay_rejects_suppressed_source_and_latent_layout_semantics() {
        let mut state_interner = ControlSequenceInterner::new();
        let mut state_vm = Vm::new(&mut state_interner);
        let outcome = state_vm.run_plain(r"\pretolerance=123");
        assert!(outcome.diagnostics.is_empty(), "{:#?}", outcome.diagnostics);
        let state_snapshot = state_vm.snapshot();
        assert!(state_snapshot.layout_integer_parameter_state.is_some());

        let mut latent_interner = ControlSequenceInterner::new();
        let mut latent_vm = Vm::new(&mut latent_interner);
        let outcome = latent_vm.run_plain(r"\def\later{\pretolerance=456}");
        assert!(outcome.diagnostics.is_empty(), "{:#?}", outcome.diagnostics);
        let latent_snapshot = latent_vm.snapshot();
        assert!(latent_snapshot.layout_integer_parameter_state.is_none());

        for (case, snapshot) in [
            ("source-created state", state_snapshot),
            ("latent source command", latent_snapshot),
        ] {
            let bundle = build_checkpoint_bundle(
                7,
                &snapshot,
                &preamble_key_for_source(r"\documentclass{article}"),
                &[],
            )
            .unwrap_or_else(|error| panic!("capture {case} checkpoint metadata: {error}"));
            let checkpoint = &bundle.checkpoints[0];

            assert!(checkpoint.meta.continuation_safety.is_safe(), "{case}");
            assert!(!checkpoint.meta.snapshot_attached, "{case}");
            assert!(
                replay_checkpoint_from_stored(checkpoint, Utf8Path::new("main.tex")).is_none(),
                "{case} must make the production checkpoint unusable, not source-replayable"
            );
        }
    }

    #[test]
    fn loads_latest_previous_internal_build_state() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().join("root")).expect("utf8 root");
        let build_root =
            Utf8PathBuf::from_path_buf(tempdir.path().join("build")).expect("utf8 build root");
        let rev_dir = build_root.join("rev-2");
        fs::create_dir_all(root.as_std_path()).expect("root dir");
        fs::create_dir_all(rev_dir.as_std_path()).expect("rev dir");
        fs::write(root.join("main.tex"), "body").expect("write source");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let shipout_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{page}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            2,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            11,
            &[checkpoint_page("p0", 0, "hash-0")],
            std::slice::from_ref(&shipout_snapshot),
            &[23],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("main.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 0,
                continuation_stack: Vec::new(),
                output_start_utf8: 0,
                page_index_after: 0,
                snapshot: preamble_snapshot.clone(),
            }],
        )
        .expect("bundle");
        fs::write(
            rev_dir.join("checkpoints.json").as_std_path(),
            serde_json::to_vec_pretty(&bundle).expect("serialize bundle"),
        )
        .expect("write checkpoints");
        fs::write(
            rev_dir.join("page-metadata.json").as_std_path(),
            serde_json::to_vec_pretty(&vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 10,
                pdf_artifact_path: Utf8PathBuf::from("rev-2/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("main.tex"),
                    start_utf8: 11,
                    end_utf8: 23,
                }],
            }])
            .expect("serialize metadata"),
        )
        .expect("write metadata");
        fs::write(rev_dir.join("output.txt").as_std_path(), "prefix tail").expect("write output");
        save_source_texts(
            &rev_dir.join("sources.json"),
            &root,
            &[Utf8PathBuf::from("main.tex")],
            &BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "body [materialized]".to_string(),
            )]),
            &BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 0,
                    end_utf8: 4,
                    output_start_utf8: 0,
                    output_end_utf8: 19,
                    rendered: "body [materialized]".to_string(),
                }],
            )]),
            &[StoredModuleTrace {
                path: Utf8PathBuf::from("main.tex"),
                source_start_utf8: 0,
                source_end_utf8: 4,
                output_start_utf8: 0,
                output_end_utf8: 4,
            }],
            &[StoredModuleCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("main.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 0,
                continuation_stack: Vec::new(),
                output_start_utf8: 0,
            }],
        )
        .expect("write sources");
        fs::write(
            rev_dir.join("aux.json").as_std_path(),
            serde_json::to_vec_pretty(&SemanticAux {
                labels: vec![tex_aux::SemanticLabel {
                    key: "sec:intro".to_string(),
                    number: "1".to_string(),
                    page: 1,
                    file: Utf8PathBuf::from("main.tex"),
                    offset_utf8: 0,
                }],
                toc: Vec::new(),
                citation_keys: vec!["alpha".to_string()],
                bibliography_inputs: vec![Utf8PathBuf::from("refs.bbl")],
                bibliography_style: Some("plain".to_string()),
                citation_mode: tex_aux::CitationMode::Auto,
                citation_aliases: Vec::new(),
                bibliography: Vec::new(),
                bibliography_titles: Vec::new(),
                bibliography_authors: Vec::new(),
                bibliography_years: Vec::new(),
                bibliography_fields: Vec::new(),
                bibliography_urls: Vec::new(),
                bibliography_dois: Vec::new(),
                bibliography_eprints: Vec::new(),
                float_captions: Vec::new(),
            })
            .expect("serialize aux"),
        )
        .expect("write aux");
        fs::write(
            rev_dir.join("semantic.aux").as_std_path(),
            tex_aux::render_concrete_semantic_aux(&SemanticAux {
                labels: vec![tex_aux::SemanticLabel {
                    key: "sec:intro".to_string(),
                    number: "1".to_string(),
                    page: 1,
                    file: Utf8PathBuf::from("main.tex"),
                    offset_utf8: 0,
                }],
                toc: Vec::new(),
                citation_keys: vec!["alpha".to_string()],
                bibliography_inputs: vec![Utf8PathBuf::from("refs.bbl")],
                bibliography_style: Some("plain".to_string()),
                citation_mode: tex_aux::CitationMode::Auto,
                citation_aliases: Vec::new(),
                bibliography: Vec::new(),
                bibliography_titles: Vec::new(),
                bibliography_authors: Vec::new(),
                bibliography_years: Vec::new(),
                bibliography_fields: Vec::new(),
                bibliography_urls: Vec::new(),
                bibliography_dois: Vec::new(),
                bibliography_eprints: Vec::new(),
                float_captions: Vec::new(),
            })
            .expect("render concrete aux"),
        )
        .expect("write concrete aux");

        let loaded = load_latest_previous_internal_build(&build_root, 3)
            .expect("load previous state")
            .expect("previous state");

        assert_eq!(loaded.rev, 2);
        assert_eq!(loaded.output, "prefix tail");
        assert_eq!(loaded.bundle.checkpoints[1].meta.source_offset_utf8, 23);
        assert_eq!(
            loaded.page_metadata[0].pdf_artifact_path,
            Utf8PathBuf::from("rev-2/pages/p0.pdf")
        );
        assert_eq!(loaded.sources[&Utf8PathBuf::from("main.tex")], "body");
        assert_eq!(
            loaded.executed_sources[&Utf8PathBuf::from("main.tex")],
            "body [materialized]"
        );
        assert_eq!(
            loaded.rewrite_spans[&Utf8PathBuf::from("main.tex")],
            vec![MaterializedRewriteSpan {
                start_utf8: 0,
                end_utf8: 4,
                output_start_utf8: 0,
                output_end_utf8: 19,
                rendered: "body [materialized]".to_string(),
            }]
        );
        assert_eq!(loaded.module_traces.len(), 1);
        assert_eq!(loaded.module_traces[0].path, Utf8PathBuf::from("main.tex"));
        assert_eq!(loaded.module_traces[0].source_start_utf8, 0);
        assert_eq!(loaded.module_traces[0].source_end_utf8, 4);
        assert_eq!(
            loaded
                .semantic_aux
                .as_ref()
                .expect("semantic aux")
                .citation_keys,
            vec!["alpha".to_string()]
        );
        assert_eq!(
            loaded.semantic_aux_payload.as_deref(),
            Some(
                fs::read(rev_dir.join("aux.json").as_std_path())
                    .expect("read aux")
                    .as_slice()
            )
        );
        assert_eq!(
            loaded.semantic_aux_concrete_payload.as_deref(),
            Some(
                fs::read(rev_dir.join("semantic.aux").as_std_path())
                    .expect("read concrete aux")
                    .as_slice()
            )
        );
        assert!(loaded.bundle.checkpoints.iter().any(|checkpoint| {
            checkpoint.meta.kind == CheckpointKind::InputBoundary
                && checkpoint.meta.module_path.as_ref() == Some(&Utf8PathBuf::from("main.tex"))
        }));
    }

    #[test]
    fn skips_corrupt_previous_internal_build_state() {
        let tempdir = tempdir().expect("tempdir");
        let build_root =
            Utf8PathBuf::from_path_buf(tempdir.path().join("build")).expect("utf8 build root");
        let rev_dir = build_root.join("rev-1");
        fs::create_dir_all(rev_dir.as_std_path()).expect("rev dir");
        fs::write(rev_dir.join("checkpoints.json"), b"{truncated")
            .expect("write corrupt checkpoint");
        fs::write(rev_dir.join("page-metadata.json"), b"[]").expect("write page metadata");
        fs::write(rev_dir.join("output.txt"), b"").expect("write output");
        fs::write(rev_dir.join("sources.json"), b"{}").expect("write sources");

        let previous = load_latest_previous_internal_build(&build_root, 2)
            .expect("corrupt cache must not fail compilation");

        assert!(previous.is_none());
    }

    #[test]
    fn earliest_changed_rewrite_span_offset_returns_first_changed_raw_offset() {
        let previous = vec![
            MaterializedRewriteSpan {
                start_utf8: 12,
                end_utf8: 24,
                output_start_utf8: 4,
                output_end_utf8: 7,
                rendered: "[1]".to_string(),
            },
            MaterializedRewriteSpan {
                start_utf8: 80,
                end_utf8: 96,
                output_start_utf8: 24,
                output_end_utf8: 28,
                rendered: "2024".to_string(),
            },
        ];
        let current = vec![
            MaterializedRewriteSpan {
                start_utf8: 12,
                end_utf8: 24,
                output_start_utf8: 4,
                output_end_utf8: 7,
                rendered: "[1]".to_string(),
            },
            MaterializedRewriteSpan {
                start_utf8: 80,
                end_utf8: 96,
                output_start_utf8: 24,
                output_end_utf8: 28,
                rendered: "2025".to_string(),
            },
        ];

        assert_eq!(
            earliest_changed_rewrite_span_offset(&previous, &current),
            Some(80)
        );
    }

    #[test]
    fn earliest_changed_rewrite_span_source_offset_returns_materialized_offset() {
        let previous = vec![
            MaterializedRewriteSpan {
                start_utf8: 12,
                end_utf8: 24,
                output_start_utf8: 4,
                output_end_utf8: 7,
                rendered: "[1]".to_string(),
            },
            MaterializedRewriteSpan {
                start_utf8: 80,
                end_utf8: 96,
                output_start_utf8: 24,
                output_end_utf8: 28,
                rendered: "2024".to_string(),
            },
        ];
        let current = vec![
            MaterializedRewriteSpan {
                start_utf8: 12,
                end_utf8: 24,
                output_start_utf8: 4,
                output_end_utf8: 7,
                rendered: "[1]".to_string(),
            },
            MaterializedRewriteSpan {
                start_utf8: 80,
                end_utf8: 96,
                output_start_utf8: 24,
                output_end_utf8: 28,
                rendered: "2025".to_string(),
            },
        ];

        assert_eq!(
            earliest_changed_rewrite_span_source_offset(&previous, &current),
            Some(24)
        );
    }

    #[test]
    fn shipout_replay_plan_chooses_checkpoint_before_dirty_page() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "aaaaaaaaaabbbbbbbbbbCCCCCCCCCC").expect("write main");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let shipout_a = compile_format_snapshot(&mut interner, r"\def\fmt{a}");
        let shipout_b = compile_format_snapshot(&mut interner, r"\def\fmt{b}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            4,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                shipout_a,
                shipout_b,
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 4,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-4/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-4/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 10,
                        end_utf8: 20,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-4/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 20,
                        end_utf8: 30,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "aaaaaaaaaabbbbbbbbbbcccccccccc".to_string(),
            )]),
            executed_sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "aaaaaaaaaabbbbbbbbbbcccccccccc".to_string(),
            )]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };
        fs::write(root.join("main.tex"), "aaaaaaaaaabbbbbbbbbbZZZZZZZZZZ").expect("rewrite main");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("main.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.checkpoint.source_offset_utf8, 20);
        assert_eq!(plan.output_prefix, "page0\npage1\n");
        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[2].meta.checkpoint_id
        );
    }

    #[test]
    fn shipout_replay_plan_uses_checkpoint_offsets_when_toplevel_spans_are_missing() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "aaaaaaaaaabbbbbbbbbbbbZZZZZZZZZZ").expect("write main");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            8,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 8,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-8/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("chapter-0.tex"),
                        start_utf8: 0,
                        end_utf8: 18,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-8/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("chapter-1.tex"),
                        start_utf8: 18,
                        end_utf8: 40,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-8/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("chapter-2.tex"),
                        start_utf8: 40,
                        end_utf8: 60,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "aaaaaaaaaabbbbbbbbbbbbcccccccccc".to_string(),
            )]),
            executed_sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "aaaaaaaaaabbbbbbbbbbbbcccccccccc".to_string(),
            )]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("main.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.checkpoint.source_offset_utf8, 20);
        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[2].meta.checkpoint_id
        );
    }

    #[test]
    fn shipout_replay_plan_uses_last_toplevel_span_when_diff_is_after_all_spans() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        let previous_source = "a".repeat(400);
        fs::write(root.join("main.tex"), &previous_source).expect("write main");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            40,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 40,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-40/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 120,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-40/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 121,
                        end_utf8: 240,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-40/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 241,
                        end_utf8: 360,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([(Utf8PathBuf::from("main.tex"), previous_source.clone())]),
            executed_sources: BTreeMap::from([(Utf8PathBuf::from("main.tex"), previous_source)]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };
        fs::write(root.join("main.tex"), format!("{}Z", "a".repeat(400))).expect("rewrite main");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("main.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 3);
        assert_eq!(plan.checkpoint.source_offset_utf8, 30);
        assert_eq!(plan.output_prefix, "page0\npage1\npage2");
        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[3].meta.checkpoint_id
        );
    }

    #[test]
    fn shipout_replay_plan_uses_module_checkpoint_for_non_toplevel_input() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/tail.tex"), "tail-B").expect("write tail");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            6,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/tail.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 14,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 2,
                snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{tail}"),
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 6,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-6/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 120,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-6/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 121,
                        end_utf8: 240,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-6/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 241,
                        end_utf8: 360,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (Utf8PathBuf::from("sections/tail.tex"), "tail-A".to_string()),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (Utf8PathBuf::from("sections/tail.tex"), "tail-A".to_string()),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/tail.tex"),
                source_start_utf8: 0,
                source_end_utf8: "tail-A".len() as u32,
                output_start_utf8: 12,
                output_end_utf8: 17,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/tail.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.checkpoint.source_offset_utf8, 14);
        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/tail.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("input boundary checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
    }

    #[test]
    fn shipout_replay_plan_uses_module_enter_checkpoint_for_deleted_input_file() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{tail}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            11,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/tail.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 14,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 2,
                snapshot: enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 11,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-11/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 120,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-11/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 121,
                        end_utf8: 240,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-11/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 241,
                        end_utf8: 360,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (Utf8PathBuf::from("sections/tail.tex"), "tail-A".to_string()),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (Utf8PathBuf::from("sections/tail.tex"), "tail-A".to_string()),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/tail.tex"),
                source_start_utf8: 0,
                source_end_utf8: "tail-A".len() as u32,
                output_start_utf8: 12,
                output_end_utf8: 17,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/tail.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/tail.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("input boundary checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.output_prefix, "page0\npage1\n");
    }

    #[test]
    fn shipout_replay_plan_prefers_earliest_enter_checkpoint_for_deleted_repeated_input_file() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let first_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{tail-a}");
        let second_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{tail-b}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            32,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship2}"),
            ],
            &[6, 12, 18],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/tail.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 8,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 6,
                    page_index_after: 1,
                    snapshot: first_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/tail.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 14,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 12,
                    page_index_after: 2,
                    snapshot: second_enter_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 32,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-32/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 120,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-32/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 121,
                        end_utf8: 240,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-32/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 241,
                        end_utf8: 360,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/tail.tex"),
                source_start_utf8: 0,
                source_end_utf8: "tail-old".len() as u32,
                output_start_utf8: 12,
                output_end_utf8: 17,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/tail.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/tail.tex"))
                    && checkpoint.meta.output_start_utf8 == 6
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("earliest repeated enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\n");
    }

    #[test]
    fn shipout_replay_plan_falls_back_to_cp0_for_deleted_input_without_enter_checkpoint() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            33,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 33,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-33/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 120,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-33/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 121,
                        end_utf8: 240,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-33/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 241,
                        end_utf8: 360,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (Utf8PathBuf::from("sections/tail.tex"), "tail-A".to_string()),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (Utf8PathBuf::from("sections/tail.tex"), "tail-A".to_string()),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/tail.tex"),
                source_start_utf8: 0,
                source_end_utf8: "tail-A".len() as u32,
                output_start_utf8: 12,
                output_end_utf8: 17,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/tail.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_keeps_deleted_input_cp0_fallback_across_multiple_changed_files() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{appendix}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            34,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 28,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 2,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 34,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-34/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 40,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-34/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 6,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-34/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/tail.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: 8,
                    output_start_utf8: 6,
                    output_end_utf8: 11,
                },
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/appendix.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: 12,
                    output_start_utf8: 12,
                    output_end_utf8: 17,
                },
            ],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("sections/tail.tex"),
                Utf8PathBuf::from("sections/appendix.tex"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_deleted_input_enter_boundary_across_multiple_changed_files() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let tail_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{tail}");
        let appendix_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{appendix}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            12,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship2}"),
            ],
            &[6, 12, 18],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/tail.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 14,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 6,
                    page_index_after: 1,
                    snapshot: tail_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/appendix.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 28,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 12,
                    page_index_after: 2,
                    snapshot: appendix_enter_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 12,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-12/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 40,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-12/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 6,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-12/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/tail.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: 8,
                    output_start_utf8: 6,
                    output_end_utf8: 11,
                },
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/appendix.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: 12,
                    output_start_utf8: 12,
                    output_end_utf8: 17,
                },
            ],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("sections/tail.tex"),
                Utf8PathBuf::from("sections/appendix.tex"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/tail.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("tail enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\n");
    }

    #[test]
    fn shipout_replay_plan_uses_input_boundary_page_index_after() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("sections_tail.tex"), "tail-new").expect("write tail");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{exit}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            16,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Exit,
                module_path: Utf8PathBuf::from("sections_tail.tex"),
                resume_path: Some(Utf8PathBuf::from("sections_tail.tex")),
                source_offset_utf8: 4,
                continuation_stack: Vec::new(),
                output_start_utf8: 8,
                page_index_after: 2,
                snapshot: exit_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 16,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-16/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections_tail.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-16/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 20,
                    text_end_utf8: 29,
                    pdf_artifact_path: Utf8PathBuf::from("rev-16/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 11,
                        end_utf8: 20,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections_tail.tex"),
                    "tail-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections_tail.tex"),
                    "tail-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections_tail.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 2);
        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections_tail.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("input boundary checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
    }

    #[test]
    fn shipout_replay_plan_uses_partial_module_trace_source_range() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg.sty"), "prefix suffix OLD").expect("write package");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            12,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 12,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-12/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-12/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 11,
                        end_utf8: 20,
                    }],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg.sty"),
                source_start_utf8: "prefix ".len() as u32,
                source_end_utf8: "prefix suffix".len() as u32,
                output_start_utf8: 10,
                output_end_utf8: 19,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        fs::write(root.join("pkg.sty"), "prefix suffiX OLD").expect("rewrite package");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("pkg.sty")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_returns_none_for_page_zero_trace_only_candidate() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg.sty"), "prefix suffix OLD").expect("write package");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            34,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{a}")],
            &[10],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 34,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 9,
                pdf_artifact_path: Utf8PathBuf::from("rev-34/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("main.tex"),
                    start_utf8: 0,
                    end_utf8: 20,
                }],
            }],
            output: "page0".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg.sty"),
                source_start_utf8: 0,
                source_end_utf8: "prefix".len() as u32,
                output_start_utf8: 0,
                output_end_utf8: 5,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        fs::write(root.join("pkg.sty"), "prefiX suffix OLD").expect("rewrite package");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("pkg.sty")],
            None,
        )
        .expect("plan");

        assert!(plan.is_none());
    }

    #[test]
    fn shipout_replay_plan_ignores_page_zero_trace_only_candidate_across_multiple_changed_files() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("pkg.sty"), "prefix suffix OLD").expect("write package");
        fs::write(root.join("sections/appendix.tex"), "appendix-old").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{appendix}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            36,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 28,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 2,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 36,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-36/pages/p0.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("main.tex"),
                            start_utf8: 0,
                            end_utf8: 40,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg.sty"),
                            start_utf8: 0,
                            end_utf8: "prefix suffix OLD".len() as u32,
                        },
                    ],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-36/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 41,
                        end_utf8: 80,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-36/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: "appendix-old".len() as u32,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg.sty"),
                source_start_utf8: 0,
                source_end_utf8: "prefix".len() as u32,
                output_start_utf8: 0,
                output_end_utf8: 5,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        fs::write(root.join("pkg.sty"), "prefiX suffix OLD").expect("rewrite package");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("rewrite appendix");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("pkg.sty"),
                Utf8PathBuf::from("sections/appendix.tex"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/appendix.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("appendix enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.output_prefix, "page0\npage1\n");
    }

    #[test]
    fn shipout_replay_plan_returns_none_for_page_zero_placeholder_only_candidate() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg.sty"), "prefix suffix OLD").expect("write package");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            37,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{a}")],
            &[10],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 37,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 9,
                pdf_artifact_path: Utf8PathBuf::from("rev-37/pages/p0.pdf"),
                source_spans: vec![
                    ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    },
                    ArtifactSourceSpan {
                        file: Utf8PathBuf::from("pkg.sty"),
                        start_utf8: 0,
                        end_utf8: "prefix suffix OLD".len() as u32,
                    },
                ],
            }],
            output: "page0".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        fs::write(root.join("pkg.sty"), "prefix suffiX OLD").expect("rewrite package");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("pkg.sty")],
            None,
        )
        .expect("plan");

        assert!(plan.is_none());
    }

    #[test]
    fn shipout_replay_plan_ignores_page_zero_placeholder_only_candidate_across_multiple_changed_files()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("pkg.sty"), "prefix suffix OLD").expect("write package");
        fs::write(root.join("sections/appendix.tex"), "appendix-old").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{appendix}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            39,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 28,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 2,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 39,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-39/pages/p0.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("main.tex"),
                            start_utf8: 0,
                            end_utf8: 40,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg.sty"),
                            start_utf8: 0,
                            end_utf8: "prefix suffix OLD".len() as u32,
                        },
                    ],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-39/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 41,
                        end_utf8: 80,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-39/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: "appendix-old".len() as u32,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        fs::write(root.join("pkg.sty"), "prefix suffiX OLD").expect("rewrite package");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("rewrite appendix");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("pkg.sty"),
                Utf8PathBuf::from("sections/appendix.tex"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/appendix.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("appendix enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.output_prefix, "page0\npage1\n");
    }

    #[test]
    fn shipout_replay_plan_clamps_trace_only_candidate_to_last_page() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg.sty"), "prefix suffix OLD").expect("write package");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            35,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 35,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-35/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-35/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 11,
                        end_utf8: 20,
                    }],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg.sty"),
                source_start_utf8: 0,
                source_end_utf8: "prefix suffix".len() as u32,
                output_start_utf8: 30,
                output_end_utf8: 40,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        fs::write(root.join("pkg.sty"), "prefix suffiX OLD").expect("rewrite package");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("pkg.sty")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_falls_back_to_cp0_when_override_changes_toplevel_earlier_than_changed_input()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "raw main").expect("write main");
        fs::write(root.join("refs.bbl"), "[1] Alpha entry.").expect("write bbl");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            18,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("refs.bbl"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 80,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 1,
                snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{refs}"),
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 18,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-18/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 40,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 23,
                    pdf_artifact_path: Utf8PathBuf::from("rev-18/pages/p1.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("main.tex"),
                            start_utf8: 41,
                            end_utf8: 120,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("refs.bbl"),
                            start_utf8: 0,
                            end_utf8: 16,
                        },
                    ],
                },
            ],
            output: "page0-cite\npage1-bib".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "raw main".to_string()),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "See [1] before bibliography. \\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("refs.bbl"),
                source_start_utf8: 0,
                source_end_utf8: 16,
                output_start_utf8: 12,
                output_end_utf8: 28,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("refs.bbl")],
            Some(&BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "See [2] before bibliography. \\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Beta entry.\n[2] Alpha entry.".to_string(),
                ),
            ])),
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 0);
        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_ignores_raw_checkpoint_offsets_for_override_only_toplevel_diff() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "Intro. Cite \\cite{alpha}. \\bibliography{refs}",
        )
        .expect("write main");
        fs::write(root.join("refs.bbl"), "[1] Alpha entry.").expect("write bbl");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            19,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[12, 24],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("refs.bbl"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 24,
                continuation_stack: Vec::new(),
                output_start_utf8: 18,
                page_index_after: 1,
                snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{refs}"),
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 19,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 18,
                    pdf_artifact_path: Utf8PathBuf::from("rev-19/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 23,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 18,
                    text_end_utf8: 32,
                    pdf_artifact_path: Utf8PathBuf::from("rev-19/pages/p1.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("main.tex"),
                            start_utf8: 23,
                            end_utf8: 48,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("refs.bbl"),
                            start_utf8: 0,
                            end_utf8: 16,
                        },
                    ],
                },
            ],
            output: "page0-cite\npage1-bib".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "Intro. Cite \\cite{alpha}. \\bibliography{refs}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "Intro. Cite [1]. \\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("refs.bbl"),
                source_start_utf8: 0,
                source_end_utf8: 16,
                output_start_utf8: 18,
                output_end_utf8: 34,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("refs.bbl")],
            Some(&BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "Intro. Cite [2]. \\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Beta entry.\n[2] Alpha entry.".to_string(),
                ),
            ])),
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 0);
        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_earlier_same_page_semantic_override_boundary() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "See \\cite{alpha}. \\bibliography{refs}",
        )
        .expect("write main");
        fs::write(root.join("refs.bbl"), "[1] Alpha entry.").expect("write bbl");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            23,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{ship0}")],
            &[24],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("refs.bbl"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 18,
                continuation_stack: Vec::new(),
                output_start_utf8: 9,
                page_index_after: 0,
                snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{refs}"),
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 23,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 24,
                pdf_artifact_path: Utf8PathBuf::from("rev-23/pages/p0.pdf"),
                source_spans: vec![
                    ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 35,
                    },
                    ArtifactSourceSpan {
                        file: Utf8PathBuf::from("refs.bbl"),
                        start_utf8: 0,
                        end_utf8: 16,
                    },
                ],
            }],
            output: "See [1].\n[1] Alpha entry.".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "See \\cite{alpha}. \\bibliography{refs}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "See [1]. \\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 4,
                    end_utf8: 16,
                    output_start_utf8: 4,
                    output_end_utf8: 7,
                    rendered: "[1]".to_string(),
                }],
            )]),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("refs.bbl"),
                source_start_utf8: 0,
                source_end_utf8: 16,
                output_start_utf8: 9,
                output_end_utf8: 25,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("refs.bbl")],
            Some(&BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "See [2]. \\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Beta entry.\n[2] Alpha entry.".to_string(),
                ),
            ])),
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 4,
                    end_utf8: 16,
                    output_start_utf8: 4,
                    output_end_utf8: 7,
                    rendered: "[2]".to_string(),
                }],
            )])),
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 0);
        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_uses_semantic_rewrite_span_for_override_only_late_toplevel_diff() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "Intro filler filler filler filler filler filler filler filler filler filler \\citeyear{beta}. \\bibliography{refs}",
        )
        .expect("write main");
        fs::write(root.join("refs.bbl"), "[1] Alpha entry.").expect("write bbl");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            22,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[70, 120],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("refs.bbl"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 101,
                continuation_stack: Vec::new(),
                output_start_utf8: 90,
                page_index_after: 1,
                snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{refs}"),
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 22,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 90,
                    pdf_artifact_path: Utf8PathBuf::from("rev-22/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 96,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 90,
                    text_end_utf8: 118,
                    pdf_artifact_path: Utf8PathBuf::from("rev-22/pages/p1.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("main.tex"),
                            start_utf8: 96,
                            end_utf8: 120,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("refs.bbl"),
                            start_utf8: 0,
                            end_utf8: 16,
                        },
                    ],
                },
            ],
            output: "page0-prefix\npage1-late".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "Intro filler filler filler filler filler filler filler filler filler filler \\citeyear{beta}. \\bibliography{refs}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "Intro filler filler filler filler filler filler filler filler filler filler 2024. \\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 77,
                    end_utf8: 92,
                    output_start_utf8: 72,
                    output_end_utf8: 76,
                    rendered: "2024".to_string(),
                }],
            )]),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("refs.bbl"),
                source_start_utf8: 0,
                source_end_utf8: 16,
                output_start_utf8: 94,
                output_end_utf8: 110,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("refs.bbl")],
            Some(&BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "Intro filler filler filler filler filler filler filler filler filler filler 2025. \\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ])),
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 77,
                    end_utf8: 92,
                    output_start_utf8: 72,
                    output_end_utf8: 76,
                    rendered: "2025".to_string(),
                }],
            )])),
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 0);
        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_uses_earliest_enter_checkpoint_for_override_only_non_toplevel_diff() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/body}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "cite \\cite{alpha}").expect("write body");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let body_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{body-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            20,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{ship0}")],
            &[10],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/body.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 0,
                continuation_stack: Vec::new(),
                output_start_utf8: 0,
                page_index_after: 0,
                snapshot: body_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 20,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 18,
                pdf_artifact_path: Utf8PathBuf::from("rev-20/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("sections/body.tex"),
                    start_utf8: 0,
                    end_utf8: 17,
                }],
            }],
            output: "body output".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite \\cite{alpha}".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite [1]".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                "cite [2]".to_string(),
            )])),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/body.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("body enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_uses_override_only_non_toplevel_boundary_without_reading_disk_file() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/body}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::create_dir_all(root.join("sections/body.tex")).expect("body dir");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let body_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{body-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            46,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{ship0}")],
            &[10],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/body.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 0,
                continuation_stack: Vec::new(),
                output_start_utf8: 0,
                page_index_after: 0,
                snapshot: body_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 46,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 18,
                pdf_artifact_path: Utf8PathBuf::from("rev-46/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("sections/body.tex"),
                    start_utf8: 0,
                    end_utf8: 17,
                }],
            }],
            output: "body output".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite \\cite{alpha}".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite [1]".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                "cite [2]".to_string(),
            )])),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/body.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("body enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_falls_back_to_cp0_for_override_only_non_toplevel_diff_without_enter_checkpoint()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/body}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "cite \\cite{alpha}").expect("write body");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            47,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{ship0}")],
            &[10],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 47,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 18,
                pdf_artifact_path: Utf8PathBuf::from("rev-47/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("sections/body.tex"),
                    start_utf8: 0,
                    end_utf8: 17,
                }],
            }],
            output: "body output".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite \\cite{alpha}".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite [1]".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                "cite [2]".to_string(),
            )])),
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_override_only_non_toplevel_cp0_fallback_over_later_changed_file()
    {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\input{sections/appendix}",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "cite \\cite{alpha}").expect("write body");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot =
            compile_format_snapshot(&mut interner, r"\def\fmt{appendix-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            48,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 22,
                continuation_stack: Vec::new(),
                output_start_utf8: 10,
                page_index_after: 1,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 48,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 10,
                    pdf_artifact_path: Utf8PathBuf::from("rev-48/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 17,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 22,
                    pdf_artifact_path: Utf8PathBuf::from("rev-48/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite \\cite{alpha}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite [1]".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/appendix.tex")],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                "cite [2]".to_string(),
            )])),
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_falls_back_to_cp0_for_override_only_non_toplevel_semantic_diff_without_enter_checkpoint()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/body}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "cite \\cite{alpha}").expect("write body");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            49,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 49,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-49/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 22,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 21,
                    pdf_artifact_path: Utf8PathBuf::from("rev-49/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 17,
                    }],
                },
            ],
            output: "page0-prefix\npage1-body".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite \\cite{alpha}".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite [1]".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 5,
                    end_utf8: 17,
                    output_start_utf8: 5,
                    output_end_utf8: 8,
                    rendered: "[1]".to_string(),
                }],
            )]),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/body.tex"),
                source_start_utf8: 0,
                source_end_utf8: 17,
                output_start_utf8: 12,
                output_end_utf8: 22,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                "cite [2]".to_string(),
            )])),
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 5,
                    end_utf8: 17,
                    output_start_utf8: 5,
                    output_end_utf8: 8,
                    rendered: "[2]".to_string(),
                }],
            )])),
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| checkpoint.meta.kind == CheckpointKind::Preamble)
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("cp0 checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_uses_enter_checkpoint_for_override_only_non_toplevel_semantic_diff() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/body}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "cite \\cite{alpha}").expect("write body");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let body_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{body-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            50,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{ship0}")],
            &[10],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/body.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 0,
                continuation_stack: Vec::new(),
                output_start_utf8: 0,
                page_index_after: 0,
                snapshot: body_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 50,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 18,
                pdf_artifact_path: Utf8PathBuf::from("rev-50/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("sections/body.tex"),
                    start_utf8: 0,
                    end_utf8: 17,
                }],
            }],
            output: "body output".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite \\cite{alpha}".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite [1]".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 5,
                    end_utf8: 17,
                    output_start_utf8: 5,
                    output_end_utf8: 8,
                    rendered: "[1]".to_string(),
                }],
            )]),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/body.tex"),
                source_start_utf8: 0,
                source_end_utf8: 17,
                output_start_utf8: 0,
                output_end_utf8: 11,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                "cite [2]".to_string(),
            )])),
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 5,
                    end_utf8: 17,
                    output_start_utf8: 5,
                    output_end_utf8: 8,
                    rendered: "[2]".to_string(),
                }],
            )])),
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/body.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("body enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_uses_enter_checkpoint_for_override_only_non_toplevel_semantic_diff_without_reading_disk_file()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/body}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::create_dir_all(root.join("sections/body.tex")).expect("body dir");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let body_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{body-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            50,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{ship0}")],
            &[10],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/body.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 0,
                continuation_stack: Vec::new(),
                output_start_utf8: 0,
                page_index_after: 0,
                snapshot: body_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 50,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 18,
                pdf_artifact_path: Utf8PathBuf::from("rev-50/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("sections/body.tex"),
                    start_utf8: 0,
                    end_utf8: 17,
                }],
            }],
            output: "body output".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite \\cite{alpha}".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite [1]".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 5,
                    end_utf8: 17,
                    output_start_utf8: 5,
                    output_end_utf8: 8,
                    rendered: "[1]".to_string(),
                }],
            )]),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/body.tex"),
                source_start_utf8: 0,
                source_end_utf8: 17,
                output_start_utf8: 0,
                output_end_utf8: 11,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                "cite [2]".to_string(),
            )])),
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 5,
                    end_utf8: 17,
                    output_start_utf8: 5,
                    output_end_utf8: 8,
                    rendered: "[2]".to_string(),
                }],
            )])),
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/body.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("body enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_override_only_non_toplevel_semantic_cp0_fallback_over_later_changed_file()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\input{sections/appendix}",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "cite \\cite{alpha}").expect("write body");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot =
            compile_format_snapshot(&mut interner, r"\def\fmt{appendix-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            51,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 22,
                continuation_stack: Vec::new(),
                output_start_utf8: 10,
                page_index_after: 1,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 51,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-51/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 17,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-51/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0-body\npage1-app".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite \\cite{alpha}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite [1]".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 5,
                    end_utf8: 17,
                    output_start_utf8: 5,
                    output_end_utf8: 8,
                    rendered: "[1]".to_string(),
                }],
            )]),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/appendix.tex")],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                "cite [2]".to_string(),
            )])),
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                vec![MaterializedRewriteSpan {
                    start_utf8: 5,
                    end_utf8: 17,
                    output_start_utf8: 5,
                    output_end_utf8: 8,
                    rendered: "[2]".to_string(),
                }],
            )])),
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_earlier_override_only_semantic_boundary_over_later_changed_file()
    {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\input{sections/appendix}",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "cite \\cite{alpha}").expect("write body");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let body_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{body-enter}");
        let appendix_enter_snapshot =
            compile_format_snapshot(&mut interner, r"\def\fmt{appendix-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            21,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/body.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 0,
                    page_index_after: 0,
                    snapshot: body_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/appendix.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 22,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 10,
                    page_index_after: 1,
                    snapshot: appendix_enter_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 21,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-21/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 17,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-21/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0-body\npage1-app".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite \\cite{alpha}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "cite [1]".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/appendix.tex")],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("sections/body.tex"),
                "cite [2]".to_string(),
            )])),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/body.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("body enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_non_toplevel_checkpoint_over_equally_early_cp0_override() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\bibliography{refs}",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "Body cite \\cite{alpha}.").expect("write body");
        fs::write(root.join("refs.bbl"), "[1] Beta entry.\n[2] Alpha entry.").expect("write bbl");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let body_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{body-enter}");
        let refs_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{refs-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            21,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{ship0}")],
            &[10],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/body.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 0,
                    page_index_after: 0,
                    snapshot: body_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("refs.bbl"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 24,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 14,
                    page_index_after: 0,
                    snapshot: refs_enter_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 21,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 32,
                pdf_artifact_path: Utf8PathBuf::from("rev-21/pages/p0.pdf"),
                source_spans: vec![
                    ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 23,
                    },
                    ArtifactSourceSpan {
                        file: Utf8PathBuf::from("refs.bbl"),
                        start_utf8: 0,
                        end_utf8: 16,
                    },
                ],
            }],
            output: "Body cite [1].\n[1] Alpha entry.".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\bibliography{refs}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "Body cite \\cite{alpha}.".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "Body cite [1].\\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "Body cite [1].".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/body.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: 23,
                    output_start_utf8: 0,
                    output_end_utf8: 13,
                },
                StoredModuleTrace {
                    path: Utf8PathBuf::from("refs.bbl"),
                    source_start_utf8: 0,
                    source_end_utf8: 16,
                    output_start_utf8: 14,
                    output_end_utf8: 30,
                },
            ],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("refs.bbl")],
            Some(&BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "Body cite [2].\\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "Body cite [2].".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Beta entry.\n[2] Alpha entry.".to_string(),
                ),
            ])),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/body.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("body enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_forces_earliest_enter_checkpoint_for_semantic_bibliography_change() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\bibliography{refs}").expect("write main");
        fs::write(root.join("refs.bbl"), "[1] Alpha entry.").expect("write bbl");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            24,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{ship0}")],
            &[30],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("refs.bbl"),
                    resume_path: Some(Utf8PathBuf::from("refs.bbl")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 8,
                    page_index_after: 0,
                    snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{refs-enter}"),
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("refs.bbl"),
                    resume_path: Some(Utf8PathBuf::from("refs.bbl")),
                    source_offset_utf8: 12,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 20,
                    page_index_after: 0,
                    snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{refs-late}"),
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 24,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 30,
                pdf_artifact_path: Utf8PathBuf::from("rev-24/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("refs.bbl"),
                    start_utf8: 0,
                    end_utf8: 16,
                }],
            }],
            output: "Prelude [1] Alpha entry.\nTail".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\bibliography{refs}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("refs.bbl"),
                source_start_utf8: 0,
                source_end_utf8: 16,
                output_start_utf8: 8,
                output_end_utf8: 24,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("refs.bbl")],
            Some(&BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{refs.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refs.bbl"),
                    "[1] Alpha revised entry.".to_string(),
                ),
            ])),
            None,
            Some(&[Utf8PathBuf::from("refs.bbl")]),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref() == Some(&Utf8PathBuf::from("refs.bbl"))
                    && checkpoint.meta.output_start_utf8 == 8
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("refs enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "Prelude ");
    }

    #[test]
    fn shipout_replay_plan_prefers_force_conservative_cp0_fallback_over_later_changed_file() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\input{sections/appendix}",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "body-new").expect("write body");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot =
            compile_format_snapshot(&mut interner, r"\def\fmt{appendix-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            28,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 12,
                continuation_stack: Vec::new(),
                output_start_utf8: 10,
                page_index_after: 1,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 28,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-28/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 21,
                    pdf_artifact_path: Utf8PathBuf::from("rev-28/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0-body\npage1-app".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("sections/body.tex"),
                Utf8PathBuf::from("sections/appendix.tex"),
            ],
            None,
            None,
            Some(&[Utf8PathBuf::from("sections/body.tex")]),
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_force_conservative_toplevel_cp0_over_later_changed_file() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\input{sections/appendix}% changed",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "body-old").expect("write body");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot =
            compile_format_snapshot(&mut interner, r"\def\fmt{appendix-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            30,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 22,
                continuation_stack: Vec::new(),
                output_start_utf8: 10,
                page_index_after: 1,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 30,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-30/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 21,
                    pdf_artifact_path: Utf8PathBuf::from("rev-30/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0-body\npage1-app".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("main.tex"),
                Utf8PathBuf::from("sections/appendix.tex"),
            ],
            None,
            None,
            Some(&[Utf8PathBuf::from("main.tex")]),
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_force_conservative_toplevel_cp0_over_later_changed_file_with_reversed_order()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\input{sections/appendix}% changed",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "body-old").expect("write body");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot =
            compile_format_snapshot(&mut interner, r"\def\fmt{appendix-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            32,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 22,
                continuation_stack: Vec::new(),
                output_start_utf8: 10,
                page_index_after: 1,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 32,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-32/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 21,
                    pdf_artifact_path: Utf8PathBuf::from("rev-32/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0-body\npage1-app".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("sections/appendix.tex"),
                Utf8PathBuf::from("main.tex"),
            ],
            None,
            None,
            Some(&[Utf8PathBuf::from("main.tex")]),
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_force_conservative_cp0_fallback_over_later_changed_file_with_reversed_order()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\input{sections/appendix}",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "body-new").expect("write body");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot =
            compile_format_snapshot(&mut interner, r"\def\fmt{appendix-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            30,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 12,
                continuation_stack: Vec::new(),
                output_start_utf8: 10,
                page_index_after: 1,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 30,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-30/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 21,
                    pdf_artifact_path: Utf8PathBuf::from("rev-30/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0-body\npage1-app".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("sections/appendix.tex"),
                Utf8PathBuf::from("sections/body.tex"),
            ],
            None,
            None,
            Some(&[Utf8PathBuf::from("sections/body.tex")]),
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_ignores_force_conservative_request_for_non_replay_dirty_file() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\input{sections/appendix}",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "body-old").expect("write body");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot =
            compile_format_snapshot(&mut interner, r"\def\fmt{appendix-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            31,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 22,
                continuation_stack: Vec::new(),
                output_start_utf8: 10,
                page_index_after: 1,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 31,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-31/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 21,
                    pdf_artifact_path: Utf8PathBuf::from("rev-31/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0-body\npage1-app".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/appendix.tex")],
            None,
            None,
            Some(&[Utf8PathBuf::from("sections/body.tex")]),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/appendix.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("appendix enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0-body");
    }

    #[test]
    fn shipout_replay_plan_prefers_force_conservative_enter_boundary_over_later_changed_file() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\input{sections/appendix}",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "body-new").expect("write body");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let body_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{body-enter}");
        let appendix_enter_snapshot =
            compile_format_snapshot(&mut interner, r"\def\fmt{appendix-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            29,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/body.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 0,
                    page_index_after: 0,
                    snapshot: body_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/appendix.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 12,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 10,
                    page_index_after: 1,
                    snapshot: appendix_enter_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 29,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-29/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 21,
                    pdf_artifact_path: Utf8PathBuf::from("rev-29/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0-body\npage1-app".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("sections/body.tex"),
                Utf8PathBuf::from("sections/appendix.tex"),
            ],
            None,
            None,
            Some(&[Utf8PathBuf::from("sections/body.tex")]),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/body.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("body enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_force_conservative_enter_boundary_over_later_changed_file_with_reversed_order()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\input{sections/body}\\input{sections/appendix}",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/body.tex"), "body-new").expect("write body");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let body_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{body-enter}");
        let appendix_enter_snapshot =
            compile_format_snapshot(&mut interner, r"\def\fmt{appendix-enter}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            31,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
            ],
            &[10, 20],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/body.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 0,
                    page_index_after: 0,
                    snapshot: body_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/appendix.tex"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 12,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 10,
                    page_index_after: 1,
                    snapshot: appendix_enter_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 31,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-31/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/body.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 21,
                    pdf_artifact_path: Utf8PathBuf::from("rev-31/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: 12,
                    }],
                },
            ],
            output: "page0-body\npage1-app".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/body}\\input{sections/appendix}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/body.tex"),
                    "body-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("sections/appendix.tex"),
                Utf8PathBuf::from("sections/body.tex"),
            ],
            None,
            None,
            Some(&[Utf8PathBuf::from("sections/body.tex")]),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/body.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("body enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_shorter_same_page_prefix_across_multiple_semantic_files() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\bibliography{refsa}\\bibliography{refsb}",
        )
        .expect("write main");
        fs::write(root.join("refsa.bbl"), "[1] Alpha entry.").expect("write refsa");
        fs::write(root.join("refsb.bbl"), "[1] Beta entry.").expect("write refsb");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            27,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{ship0}")],
            &[48],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("refsa.bbl"),
                    resume_path: Some(Utf8PathBuf::from("refsa.bbl")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 8,
                    page_index_after: 0,
                    snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{refsa-enter}"),
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("refsb.bbl"),
                    resume_path: Some(Utf8PathBuf::from("refsb.bbl")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 24,
                    page_index_after: 0,
                    snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{refsb-enter}"),
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 27,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 48,
                pdf_artifact_path: Utf8PathBuf::from("rev-27/pages/p0.pdf"),
                source_spans: vec![
                    ArtifactSourceSpan {
                        file: Utf8PathBuf::from("refsa.bbl"),
                        start_utf8: 0,
                        end_utf8: 16,
                    },
                    ArtifactSourceSpan {
                        file: Utf8PathBuf::from("refsb.bbl"),
                        start_utf8: 0,
                        end_utf8: 15,
                    },
                ],
            }],
            output: "Prelude [1] Alpha entry. Middle [1] Beta entry.".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\bibliography{refsa}\\bibliography{refsb}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsa.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsb.bbl"),
                    "[1] Beta entry.".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{refsa.bbl}\\input{refsb.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsa.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsb.bbl"),
                    "[1] Beta entry.".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![
                StoredModuleTrace {
                    path: Utf8PathBuf::from("refsa.bbl"),
                    source_start_utf8: 0,
                    source_end_utf8: 16,
                    output_start_utf8: 8,
                    output_end_utf8: 24,
                },
                StoredModuleTrace {
                    path: Utf8PathBuf::from("refsb.bbl"),
                    source_start_utf8: 0,
                    source_end_utf8: 15,
                    output_start_utf8: 32,
                    output_end_utf8: 47,
                },
            ],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("refsb.bbl"),
                Utf8PathBuf::from("refsa.bbl"),
            ],
            Some(&BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{refsa.bbl}\\input{refsb.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsa.bbl"),
                    "[1] Alpha revised entry.".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsb.bbl"),
                    "[1] Beta revised entry.".to_string(),
                ),
            ])),
            None,
            Some(&[
                Utf8PathBuf::from("refsb.bbl"),
                Utf8PathBuf::from("refsa.bbl"),
            ]),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref() == Some(&Utf8PathBuf::from("refsa.bbl"))
                    && checkpoint.meta.output_start_utf8 == 8
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("refsa enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "Prelude ");
    }

    #[test]
    fn shipout_replay_plan_prefers_earlier_page_across_multiple_semantic_files() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "\\section{Intro}\\bibliography{refsa}\\bibliography{refsb}",
        )
        .expect("write main");
        fs::write(root.join("refsa.bbl"), "[1] Alpha entry.").expect("write refsa");
        fs::write(root.join("refsb.bbl"), "[1] Beta entry.").expect("write refsb");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            28,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{ship0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship1}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{ship2}"),
            ],
            &[8, 32, 64],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("refsa.bbl"),
                    resume_path: Some(Utf8PathBuf::from("refsa.bbl")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 32,
                    page_index_after: 1,
                    snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{refsa-enter}"),
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("refsb.bbl"),
                    resume_path: Some(Utf8PathBuf::from("refsb.bbl")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 64,
                    page_index_after: 2,
                    snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{refsb-enter}"),
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 28,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 31,
                    pdf_artifact_path: Utf8PathBuf::from("rev-28/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 56,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 32,
                    text_end_utf8: 63,
                    pdf_artifact_path: Utf8PathBuf::from("rev-28/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("refsa.bbl"),
                        start_utf8: 0,
                        end_utf8: 16,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 64,
                    text_end_utf8: 95,
                    pdf_artifact_path: Utf8PathBuf::from("rev-28/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("refsb.bbl"),
                        start_utf8: 0,
                        end_utf8: 15,
                    }],
                },
            ],
            output: "Prelude page. Alpha page. Beta page.".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\section{Intro}\\bibliography{refsa}\\bibliography{refsb}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsa.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsb.bbl"),
                    "[1] Beta entry.".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\section{Intro}\\input{refsa.bbl}\\input{refsb.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsa.bbl"),
                    "[1] Alpha entry.".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsb.bbl"),
                    "[1] Beta entry.".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![
                StoredModuleTrace {
                    path: Utf8PathBuf::from("refsa.bbl"),
                    source_start_utf8: 0,
                    source_end_utf8: 16,
                    output_start_utf8: 32,
                    output_end_utf8: 48,
                },
                StoredModuleTrace {
                    path: Utf8PathBuf::from("refsb.bbl"),
                    source_start_utf8: 0,
                    source_end_utf8: 15,
                    output_start_utf8: 64,
                    output_end_utf8: 79,
                },
            ],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan_with_spans(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("refsb.bbl"),
                Utf8PathBuf::from("refsa.bbl"),
            ],
            Some(&BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\section{Intro}\\input{refsa.bbl}\\input{refsb.bbl}".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsa.bbl"),
                    "[1] Alpha revised entry.".to_string(),
                ),
                (
                    Utf8PathBuf::from("refsb.bbl"),
                    "[1] Beta revised entry.".to_string(),
                ),
            ])),
            None,
            Some(&[
                Utf8PathBuf::from("refsb.bbl"),
                Utf8PathBuf::from("refsa.bbl"),
            ]),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref() == Some(&Utf8PathBuf::from("refsa.bbl"))
                    && checkpoint.meta.page_index_after == 1
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("refsa enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "Prelude page. Alpha page. Beta p");
    }

    #[test]
    fn shipout_replay_plan_prefers_trace_page_over_earlier_placeholder_span() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg.sty"), "prefix suffix OLD").expect("write package");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            14,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 14,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-14/pages/p0.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("main.tex"),
                            start_utf8: 0,
                            end_utf8: 10,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg.sty"),
                            start_utf8: 0,
                            end_utf8: 16,
                        },
                    ],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-14/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 11,
                        end_utf8: 20,
                    }],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg.sty"),
                source_start_utf8: "prefix ".len() as u32,
                source_end_utf8: "prefix suffix".len() as u32,
                output_start_utf8: 10,
                output_end_utf8: 19,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        fs::write(root.join("pkg.sty"), "prefix suffiX OLD").expect("rewrite package");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("pkg.sty")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_uses_last_placeholder_page_when_diff_is_after_all_spans() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg.sty"), "prefix suffix OLD").expect("write package");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            36,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 36,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-36/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-36/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("pkg.sty"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 20,
                    text_end_utf8: 29,
                    pdf_artifact_path: Utf8PathBuf::from("rev-36/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("pkg.sty"),
                        start_utf8: 8,
                        end_utf8: "prefix suffix OLD".len() as u32,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        fs::write(root.join("pkg.sty"), "prefix suffix OLD EXTRA").expect("rewrite package");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("pkg.sty")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.output_prefix, "page0\npage1\npage2");
    }

    #[test]
    fn shipout_replay_plan_falls_back_to_placeholder_page_when_trace_is_out_of_range() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg.sty"), "prefix suffix OLD").expect("write package");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            38,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 38,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-38/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-38/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("pkg.sty"),
                        start_utf8: 0,
                        end_utf8: "prefix suffix OLD".len() as u32,
                    }],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg.sty"),
                source_start_utf8: "prefix ".len() as u32,
                source_end_utf8: "prefix suffix".len() as u32,
                output_start_utf8: 10,
                output_end_utf8: 19,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        fs::write(root.join("pkg.sty"), "Prefix suffix OLD").expect("rewrite package");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("pkg.sty")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_ignores_partial_module_trace_outside_changed_range() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg.sty"), "prefix suffix OLD").expect("write package");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            13,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 13,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-13/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-13/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 11,
                        end_utf8: 20,
                    }],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg.sty"),
                source_start_utf8: "prefix ".len() as u32,
                source_end_utf8: "prefix suffix".len() as u32,
                output_start_utf8: 10,
                output_end_utf8: 19,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        fs::write(root.join("pkg.sty"), "Prefix suffix OLD").expect("rewrite package");

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("pkg.sty")],
            None,
        )
        .expect("plan");

        assert!(plan.is_none());
    }

    #[test]
    fn shipout_replay_plan_returns_none_when_no_files_changed() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            14,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{a}")],
            &[10],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 14,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 9,
                pdf_artifact_path: Utf8PathBuf::from("rev-14/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("main.tex"),
                    start_utf8: 0,
                    end_utf8: 10,
                }],
            }],
            output: "page0".to_string(),
            sources: BTreeMap::from([(Utf8PathBuf::from("main.tex"), "main body".to_string())]),
            executed_sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "main body".to_string(),
            )]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan =
            select_shipout_replay_plan(&previous, &root, Utf8Path::new("main.tex"), &[], None)
                .expect("plan");

        assert!(plan.is_none());
    }

    #[test]
    fn shipout_replay_plan_returns_none_when_changed_file_cannot_be_read() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections/tail.tex")).expect("tail dir");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            44,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/tail.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 14,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 1,
                snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{tail}"),
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 44,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-44/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 120,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-44/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/tail.tex")],
            None,
        )
        .expect("plan");

        assert!(plan.is_none());
    }

    #[test]
    fn shipout_replay_plan_returns_none_for_readable_untracked_changed_file() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("notes.txt"), "fresh scratch notes").expect("write notes");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            46,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{a}")],
            &[10],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 46,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 9,
                pdf_artifact_path: Utf8PathBuf::from("rev-46/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("main.tex"),
                    start_utf8: 0,
                    end_utf8: 9,
                }],
            }],
            output: "page0".to_string(),
            sources: BTreeMap::from([(Utf8PathBuf::from("main.tex"), "main body".to_string())]),
            executed_sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "main body".to_string(),
            )]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("notes.txt")],
            None,
        )
        .expect("plan");

        assert!(plan.is_none());
    }

    #[test]
    fn shipout_replay_plan_returns_none_when_later_changed_file_is_readable_but_untracked() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");
        fs::write(root.join("notes.txt"), "fresh scratch notes").expect("write notes");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{appendix}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            47,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 28,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 2,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 47,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-47/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 40,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-47/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-47/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: "appendix-old".len() as u32,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/tail.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: 8,
                    output_start_utf8: 6,
                    output_end_utf8: 11,
                },
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/appendix.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: "appendix-old".len() as u32,
                    output_start_utf8: 12,
                    output_end_utf8: 17,
                },
            ],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("sections/appendix.tex"),
                Utf8PathBuf::from("notes.txt"),
            ],
            None,
        )
        .expect("plan");

        assert!(plan.is_none());
    }

    #[test]
    fn shipout_replay_plan_ignores_earlier_readable_untracked_changed_file_before_later_candidate()
    {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");
        fs::write(root.join("notes.txt"), "fresh scratch notes").expect("write notes");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{appendix}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            48,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 28,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 2,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 48,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-48/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 40,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-48/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-48/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: "appendix-old".len() as u32,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/tail.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: 8,
                    output_start_utf8: 6,
                    output_end_utf8: 11,
                },
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/appendix.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: "appendix-old".len() as u32,
                    output_start_utf8: 12,
                    output_end_utf8: 17,
                },
            ],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("notes.txt"),
                Utf8PathBuf::from("sections/appendix.tex"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/appendix.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("appendix enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.output_prefix, "page0\npage1\n");
    }

    #[test]
    fn shipout_replay_plan_returns_none_when_earlier_changed_file_cannot_be_read_before_later_candidate()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections/tail.tex")).expect("tail dir");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{appendix}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            49,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 28,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 2,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 49,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-49/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 40,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-49/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-49/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: "appendix-old".len() as u32,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/tail.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: 8,
                    output_start_utf8: 6,
                    output_end_utf8: 11,
                },
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/appendix.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: "appendix-old".len() as u32,
                    output_start_utf8: 12,
                    output_end_utf8: 17,
                },
            ],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("sections/tail.tex"),
                Utf8PathBuf::from("sections/appendix.tex"),
            ],
            None,
        )
        .expect("plan");

        assert!(plan.is_none());
    }

    #[test]
    fn shipout_replay_plan_returns_none_when_later_changed_file_cannot_be_read() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections/tail.tex")).expect("tail dir");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/appendix.tex"), "appendix-new").expect("write appendix");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let appendix_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{appendix}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            45,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/appendix.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 28,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 2,
                snapshot: appendix_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 45,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-45/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 40,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-45/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 8,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-45/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/appendix.tex"),
                        start_utf8: 0,
                        end_utf8: "appendix-old".len() as u32,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/appendix.tex"),
                    "appendix-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/tail.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: 8,
                    output_start_utf8: 6,
                    output_end_utf8: 11,
                },
                StoredModuleTrace {
                    path: Utf8PathBuf::from("sections/appendix.tex"),
                    source_start_utf8: 0,
                    source_end_utf8: "appendix-old".len() as u32,
                    output_start_utf8: 12,
                    output_end_utf8: 17,
                },
            ],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("sections/appendix.tex"),
                Utf8PathBuf::from("sections/tail.tex"),
            ],
            None,
        )
        .expect("plan");

        assert!(plan.is_none());
    }

    #[test]
    fn shipout_replay_plan_ignores_identical_source_override() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            15,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{a}")],
            &[10],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 15,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 9,
                pdf_artifact_path: Utf8PathBuf::from("rev-15/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("main.tex"),
                    start_utf8: 0,
                    end_utf8: 10,
                }],
            }],
            output: "page0".to_string(),
            sources: BTreeMap::from([(Utf8PathBuf::from("main.tex"), "main body".to_string())]),
            executed_sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "main body".to_string(),
            )]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "main body".to_string(),
            )])),
        )
        .expect("plan");

        assert!(plan.is_none());
    }

    #[test]
    fn shipout_replay_plan_ignores_identical_override_when_other_file_changed() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/tail.tex"), "tail-new").expect("write tail");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let tail_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{tail}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            40,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("sections/tail.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 14,
                continuation_stack: Vec::new(),
                output_start_utf8: 12,
                page_index_after: 2,
                snapshot: tail_enter_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 40,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-40/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 120,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 11,
                    pdf_artifact_path: Utf8PathBuf::from("rev-40/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 121,
                        end_utf8: 240,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 12,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-40/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 241,
                        end_utf8: 360,
                    }],
                },
            ],
            output: "page0\npage1\npage2".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "tail-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/tail.tex"),
                source_start_utf8: 0,
                source_end_utf8: "tail-old".len() as u32,
                output_start_utf8: 12,
                output_end_utf8: 17,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/tail.tex")],
            Some(&BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "main body".to_string(),
            )])),
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/tail.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("tail enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.output_prefix, "page0\npage1\n");
    }

    #[test]
    fn shipout_replay_plan_uses_input_boundary_for_toplevel_edit_after_include() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "intro \\input{sections/tail} after-new",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/tail.tex"), "tail-body").expect("write tail");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let tail_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{tail-exit}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            7,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[checkpoint_page("p0", 0, "hash-0")],
            &[compile_format_snapshot(&mut interner, r"\def\fmt{page0}")],
            &[40],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Exit,
                module_path: Utf8PathBuf::from("sections/tail.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 27,
                continuation_stack: Vec::new(),
                output_start_utf8: 8,
                page_index_after: 0,
                snapshot: tail_exit_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 7,
            bundle,
            page_metadata: vec![PageArtifactMeta {
                page_id: "p0".to_string(),
                index: 0,
                line_count: 1,
                width_pt: 612,
                height_pt: 792,
                natural_size_pt: None,
                content_hash: "hash-0".to_string(),
                text_start_utf8: 0,
                text_end_utf8: 18,
                pdf_artifact_path: Utf8PathBuf::from("rev-7/pages/p0.pdf"),
                source_spans: vec![ArtifactSourceSpan {
                    file: Utf8PathBuf::from("main.tex"),
                    start_utf8: 0,
                    end_utf8: 36,
                }],
            }],
            output: "intro tail after-old".to_string(),
            sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "intro \\input{sections/tail} after-old".to_string(),
            )]),
            executed_sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "intro \\input{sections/tail} after-old".to_string(),
            )]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("main.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Exit)
                    && checkpoint.meta.resume_path.as_ref() == Some(&Utf8PathBuf::from("main.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("input boundary checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.checkpoint.resume_path, Utf8PathBuf::from("main.tex"));
        assert_eq!(plan.checkpoint.source_offset_utf8, 27);
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "intro ta");
    }

    #[test]
    fn shipout_replay_plan_prefers_input_boundary_over_equally_early_toplevel_shipout_candidate() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(
            root.join("main.tex"),
            "page0 words \\input{sections/tail} page1 changed text",
        )
        .expect("write main");
        fs::write(root.join("sections/tail.tex"), "tail-body").expect("write tail");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let tail_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{tail-exit}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            39,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{page0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{page1}"),
            ],
            &[10, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Exit,
                module_path: Utf8PathBuf::from("sections/tail.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 32,
                continuation_stack: Vec::new(),
                output_start_utf8: 10,
                page_index_after: 1,
                snapshot: tail_exit_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 39,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-39/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 31,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-39/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 32,
                        end_utf8: 64,
                    }],
                },
            ],
            output: "page0-----page1-----".to_string(),
            sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "page0 words \\input{sections/tail} page1 old text".to_string(),
            )]),
            executed_sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "page0 words \\input{sections/tail} page1 old text".to_string(),
            )]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("main.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Exit)
                    && checkpoint.meta.resume_path.as_ref() == Some(&Utf8PathBuf::from("main.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("input boundary checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0-----");
    }

    #[test]
    fn shipout_replay_plan_prefers_toplevel_shipout_candidate_when_prefix_is_longer() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(
            root.join("main.tex"),
            "page0 words \\input{sections/tail} page1 changed text",
        )
        .expect("write main");
        fs::write(root.join("sections/tail.tex"), "tail-body").expect("write tail");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let tail_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{tail-exit}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            43,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{page0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{page1}"),
            ],
            &[10, 30],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Exit,
                module_path: Utf8PathBuf::from("sections/tail.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 32,
                continuation_stack: Vec::new(),
                output_start_utf8: 8,
                page_index_after: 1,
                snapshot: tail_exit_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 43,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-43/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 31,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-43/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 32,
                        end_utf8: 64,
                    }],
                },
            ],
            output: "page0-----page1-----".to_string(),
            sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "page0 words \\input{sections/tail} page1 old text".to_string(),
            )]),
            executed_sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "page0 words \\input{sections/tail} page1 old text".to_string(),
            )]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("main.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::Shipout
                    && checkpoint.meta.page_index_after == 1
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("page-1 shipout checkpoint");
        let input_boundary_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Exit)
                    && checkpoint.meta.resume_path.as_ref() == Some(&Utf8PathBuf::from("main.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("input boundary checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_ne!(plan.checkpoint_id, input_boundary_checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0-----");
    }

    #[test]
    fn shipout_replay_plan_prefers_checkpoint_offset_over_earlier_toplevel_span() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "AAAA BBBB changed").expect("write main");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            15,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[4, 12],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 15,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-15/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 20,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-15/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 21,
                        end_utf8: 40,
                    }],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([(Utf8PathBuf::from("main.tex"), "AAAA BBBB old".to_string())]),
            executed_sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "AAAA BBBB old".to_string(),
            )]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("main.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_prefers_more_conservative_candidate_across_multiple_changed_files() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "Xain body").expect("write current main");
        fs::write(root.join("pkg.sty"), "prefix suffiX OLD").expect("write current package");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            25,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 25,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-25/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-25/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("pkg.sty"),
                        start_utf8: 0,
                        end_utf8: 18,
                    }],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg.sty"),
                    "prefix suffix OLD".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg.sty"),
                source_start_utf8: "prefix ".len() as u32,
                source_end_utf8: "prefix suffix".len() as u32,
                output_start_utf8: 10,
                output_end_utf8: 19,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("main.tex"), Utf8PathBuf::from("pkg.sty")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(
            plan.checkpoint_id,
            previous.bundle.checkpoints[0].meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 0);
        assert_eq!(plan.output_prefix, "");
    }

    #[test]
    fn shipout_replay_plan_prefers_shorter_prefix_when_changed_files_share_start_page() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg-a.sty"), "prefiX suffix A").expect("write pkg a");
        fs::write(root.join("pkg-b.sty"), "prefix suffiX B").expect("write pkg b");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            26,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 26,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-26/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 24,
                    pdf_artifact_path: Utf8PathBuf::from("rev-26/pages/p1.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-a.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-b.sty"),
                            start_utf8: 0,
                            end_utf8: 16,
                        },
                    ],
                },
            ],
            output: "page0\npage1-trailer".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![
                StoredModuleTrace {
                    path: Utf8PathBuf::from("pkg-a.sty"),
                    source_start_utf8: 0,
                    source_end_utf8: 6,
                    output_start_utf8: 10,
                    output_end_utf8: 13,
                },
                StoredModuleTrace {
                    path: Utf8PathBuf::from("pkg-b.sty"),
                    source_start_utf8: 7,
                    source_end_utf8: 13,
                    output_start_utf8: 14,
                    output_end_utf8: 19,
                },
            ],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("pkg-a.sty"),
                Utf8PathBuf::from("pkg-b.sty"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_prefers_shorter_prefix_over_more_specific_same_page_candidate() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg-a.sty"), "prefiX suffix A").expect("write pkg a");
        fs::write(root.join("pkg-b.sty"), "prefix suffiX B").expect("write pkg b");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            27,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("pkg-b.sty"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 7,
                continuation_stack: Vec::new(),
                output_start_utf8: 14,
                page_index_after: 1,
                snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{pkg-b}"),
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 27,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-27/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 24,
                    pdf_artifact_path: Utf8PathBuf::from("rev-27/pages/p1.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-a.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-b.sty"),
                            start_utf8: 0,
                            end_utf8: 16,
                        },
                    ],
                },
            ],
            output: "page0\npage1-trailer".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg-a.sty"),
                source_start_utf8: 0,
                source_end_utf8: 6,
                output_start_utf8: 10,
                output_end_utf8: 13,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("pkg-b.sty"),
                Utf8PathBuf::from("pkg-a.sty"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::Shipout
                    && checkpoint.meta.page_index_after == 1
            })
            .expect("page-1 shipout checkpoint");
        let longer_prefix_checkpoint = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref() == Some(&Utf8PathBuf::from("pkg-b.sty"))
            })
            .expect("pkg-b input boundary");
        assert_eq!(plan.checkpoint_id, expected_checkpoint.meta.checkpoint_id);
        assert_ne!(
            plan.checkpoint_id,
            longer_prefix_checkpoint.meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_prefers_more_specific_candidate_when_changed_files_share_page_and_prefix()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg-a.sty"), "prefix suffiX A").expect("write pkg a");
        fs::write(root.join("pkg-b.sty"), "prefix suffiX B").expect("write pkg b");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            28,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("pkg-b.sty"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 0,
                continuation_stack: Vec::new(),
                output_start_utf8: 10,
                page_index_after: 1,
                snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{pkg-b}"),
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 28,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-28/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-28/pages/p1.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-a.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-b.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                    ],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg-a.sty"),
                source_start_utf8: 7,
                source_end_utf8: 13,
                output_start_utf8: 10,
                output_end_utf8: 19,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("pkg-a.sty"),
                Utf8PathBuf::from("pkg-b.sty"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref() == Some(&Utf8PathBuf::from("pkg-b.sty"))
            })
            .expect("pkg-b input boundary");
        assert_eq!(plan.checkpoint_id, expected_checkpoint.meta.checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_keeps_more_specific_existing_candidate_when_later_changed_file_is_less_specific()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg-a.sty"), "prefix suffiX A").expect("write pkg a");
        fs::write(root.join("pkg-b.sty"), "prefix suffiX B").expect("write pkg b");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            29,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("pkg-b.sty"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 0,
                continuation_stack: Vec::new(),
                output_start_utf8: 10,
                page_index_after: 1,
                snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{pkg-b}"),
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 29,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-29/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-29/pages/p1.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-a.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-b.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                    ],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg-a.sty"),
                source_start_utf8: 7,
                source_end_utf8: 13,
                output_start_utf8: 10,
                output_end_utf8: 19,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("pkg-b.sty"),
                Utf8PathBuf::from("pkg-a.sty"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref() == Some(&Utf8PathBuf::from("pkg-b.sty"))
            })
            .expect("pkg-b input boundary");
        assert_eq!(plan.checkpoint_id, expected_checkpoint.meta.checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_keeps_existing_candidate_when_same_page_prefix_and_specificity_tie() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg-a.sty"), "prefix suffiX A").expect("write pkg a");
        fs::write(root.join("pkg-b.sty"), "prefix suffiX B").expect("write pkg b");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            30,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("pkg-a.sty"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 10,
                    page_index_after: 1,
                    snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{pkg-a}"),
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("pkg-b.sty"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 10,
                    page_index_after: 1,
                    snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{pkg-b}"),
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 30,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-30/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-30/pages/p1.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-a.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-b.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                    ],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("pkg-a.sty"),
                Utf8PathBuf::from("pkg-b.sty"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref() == Some(&Utf8PathBuf::from("pkg-a.sty"))
            })
            .expect("pkg-a input boundary");
        assert_eq!(plan.checkpoint_id, expected_checkpoint.meta.checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_keeps_first_changed_file_when_same_page_prefix_and_specificity_tie_is_reversed()
     {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg-a.sty"), "prefix suffiX A").expect("write pkg a");
        fs::write(root.join("pkg-b.sty"), "prefix suffiX B").expect("write pkg b");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            31,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("pkg-a.sty"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 10,
                    page_index_after: 1,
                    snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{pkg-a}"),
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("pkg-b.sty"),
                    resume_path: Some(Utf8PathBuf::from("main.tex")),
                    source_offset_utf8: 0,
                    continuation_stack: Vec::new(),
                    output_start_utf8: 10,
                    page_index_after: 1,
                    snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{pkg-b}"),
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 31,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-31/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 19,
                    pdf_artifact_path: Utf8PathBuf::from("rev-31/pages/p1.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-a.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-b.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                    ],
                },
            ],
            output: "page0\npage1".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("pkg-b.sty"),
                Utf8PathBuf::from("pkg-a.sty"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref() == Some(&Utf8PathBuf::from("pkg-b.sty"))
            })
            .expect("pkg-b input boundary");
        assert_eq!(plan.checkpoint_id, expected_checkpoint.meta.checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_keeps_shorter_prefix_candidate_when_later_changed_file_is_more_specific()
    {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "main body").expect("write main");
        fs::write(root.join("pkg-a.sty"), "prefiX suffix A").expect("write pkg a");
        fs::write(root.join("pkg-b.sty"), "prefix suffiX B").expect("write pkg b");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            30,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Enter,
                module_path: Utf8PathBuf::from("pkg-b.sty"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 7,
                continuation_stack: Vec::new(),
                output_start_utf8: 14,
                page_index_after: 1,
                snapshot: compile_format_snapshot(&mut interner, r"\def\fmt{pkg-b}"),
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 30,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 9,
                    pdf_artifact_path: Utf8PathBuf::from("rev-30/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 10,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 10,
                    text_end_utf8: 24,
                    pdf_artifact_path: Utf8PathBuf::from("rev-30/pages/p1.pdf"),
                    source_spans: vec![
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-a.sty"),
                            start_utf8: 0,
                            end_utf8: 15,
                        },
                        ArtifactSourceSpan {
                            file: Utf8PathBuf::from("pkg-b.sty"),
                            start_utf8: 0,
                            end_utf8: 16,
                        },
                    ],
                },
            ],
            output: "page0\npage1-trailer".to_string(),
            sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (Utf8PathBuf::from("main.tex"), "main body".to_string()),
                (
                    Utf8PathBuf::from("pkg-a.sty"),
                    "prefix suffix A".to_string(),
                ),
                (
                    Utf8PathBuf::from("pkg-b.sty"),
                    "prefix suffix B".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("pkg-a.sty"),
                source_start_utf8: 0,
                source_end_utf8: 6,
                output_start_utf8: 10,
                output_end_utf8: 13,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[
                Utf8PathBuf::from("pkg-a.sty"),
                Utf8PathBuf::from("pkg-b.sty"),
            ],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::Shipout
                    && checkpoint.meta.page_index_after == 1
            })
            .expect("page-1 shipout checkpoint");
        let later_more_specific_checkpoint = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.module_path.as_ref() == Some(&Utf8PathBuf::from("pkg-b.sty"))
            })
            .expect("pkg-b input boundary");
        assert_eq!(plan.checkpoint_id, expected_checkpoint.meta.checkpoint_id);
        assert_ne!(
            plan.checkpoint_id,
            later_more_specific_checkpoint.meta.checkpoint_id
        );
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\npage");
    }

    #[test]
    fn shipout_replay_plan_prefers_earliest_occurrence_for_repeated_include_file_edits() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(
            root.join("sections/tail.tex"),
            "before \\input{sections/child} after-new",
        )
        .expect("write tail");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let first_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{first}");
        let second_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{second}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            12,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
                checkpoint_page("p3", 3, "hash-3"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{d}"),
            ],
            &[10, 20, 30, 40],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/tail.tex")),
                    source_offset_utf8: 29,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 18,
                    }],
                    output_start_utf8: 12,
                    page_index_after: 1,
                    snapshot: first_exit_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/tail.tex")),
                    source_offset_utf8: 29,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 54,
                    }],
                    output_start_utf8: 28,
                    page_index_after: 3,
                    snapshot: second_exit_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 12,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 8,
                    pdf_artifact_path: Utf8PathBuf::from("rev-12/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 20,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 8,
                    text_end_utf8: 16,
                    pdf_artifact_path: Utf8PathBuf::from("rev-12/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 40,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 16,
                    text_end_utf8: 24,
                    pdf_artifact_path: Utf8PathBuf::from("rev-12/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 20,
                        end_utf8: 60,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p3".to_string(),
                    index: 3,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-3".to_string(),
                    text_start_utf8: 24,
                    text_end_utf8: 32,
                    pdf_artifact_path: Utf8PathBuf::from("rev-12/pages/p3.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/tail.tex"),
                        start_utf8: 0,
                        end_utf8: 40,
                    }],
                },
            ],
            output: "page0\nfirst-tail\npage2\nsecond-tail".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "head \\input{sections/tail} mid \\input{sections/tail} tail".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "before \\input{sections/child} after-old".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "head \\input{sections/tail} mid \\input{sections/tail} tail".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/tail.tex"),
                    "before \\input{sections/child} after-old".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/tail.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/tail.tex"))
                    && checkpoint.meta.output_start_utf8 == 12
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("first occurrence checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(
            plan.checkpoint.continuation_stack,
            vec![VmReplayFrame {
                path: Utf8PathBuf::from("main.tex"),
                source_offset_utf8: 18,
            }]
        );
    }

    #[test]
    fn shipout_replay_plan_clamps_toplevel_input_boundary_to_last_page() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("main.tex"),
            "intro \\input{sections/tail} epilogue-new",
        )
        .expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/tail.tex"), "tail-body").expect("write tail");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let tail_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{tail-exit}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            10,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{page0}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{page1}"),
            ],
            &[10, 20],
            &[InputBoundaryCheckpoint {
                kind: VmModuleCheckpointKind::Exit,
                module_path: Utf8PathBuf::from("sections/tail.tex"),
                resume_path: Some(Utf8PathBuf::from("main.tex")),
                source_offset_utf8: 27,
                continuation_stack: Vec::new(),
                output_start_utf8: 19,
                page_index_after: 1,
                snapshot: tail_exit_snapshot,
            }],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 10,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 8,
                    pdf_artifact_path: Utf8PathBuf::from("rev-10/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 24,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 8,
                    text_end_utf8: 17,
                    pdf_artifact_path: Utf8PathBuf::from("rev-10/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 24,
                        end_utf8: 42,
                    }],
                },
            ],
            output: "intro tail epilogue".to_string(),
            sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "intro \\input{sections/tail} epilogue-old".to_string(),
            )]),
            executed_sources: BTreeMap::from([(
                Utf8PathBuf::from("main.tex"),
                "intro \\input{sections/tail} epilogue-old".to_string(),
            )]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("main.tex")],
            None,
        )
        .expect("plan")
        .expect("shipout replay plan");

        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "intro tail epilogue");
    }

    #[test]
    fn shipout_replay_plan_prefers_nested_exit_checkpoint_inside_changed_file() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/parent}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(
            root.join("sections/parent.tex"),
            "before \\input{sections/child} after-new",
        )
        .expect("write parent");
        fs::write(root.join("sections/child.tex"), "nested").expect("write child");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let nested_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{enter}");
        let nested_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{exit}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            9,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 7,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 8,
                    page_index_after: 1,
                    snapshot: nested_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 29,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 15,
                    page_index_after: 2,
                    snapshot: nested_exit_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 9,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-9/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 24,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 14,
                    pdf_artifact_path: Utf8PathBuf::from("rev-9/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 0,
                        end_utf8: 29,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 15,
                    text_end_utf8: 24,
                    pdf_artifact_path: Utf8PathBuf::from("rev-9/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 29,
                        end_utf8: 40,
                    }],
                },
            ],
            output: "page0\nnested\npage2".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/child.tex"),
                source_start_utf8: 0,
                source_end_utf8: "nested".len() as u32,
                output_start_utf8: 8,
                output_end_utf8: 14,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/parent.tex")],
            None,
        )
        .expect("plan")
        .expect("nested replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Exit)
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/parent.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("nested exit checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(
            plan.checkpoint.resume_path,
            Utf8PathBuf::from("sections/parent.tex")
        );
        assert_eq!(
            plan.checkpoint.continuation_stack,
            vec![VmReplayFrame {
                path: Utf8PathBuf::from("main.tex"),
                source_offset_utf8: 22,
            }]
        );
        assert_eq!(plan.checkpoint.source_offset_utf8, 29);
        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.output_prefix, "page0\nnested\npa");
    }

    #[test]
    fn shipout_replay_plan_keeps_later_output_boundary_for_same_continuation_stack() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/parent}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(
            root.join("sections/parent.tex"),
            "before \\input{sections/child} after-old trailer-new",
        )
        .expect("write parent");
        fs::write(root.join("sections/child.tex"), "nested").expect("write child");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let nested_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{enter}");
        let early_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{early}");
        let later_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{later}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            33,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
                checkpoint_page("p3", 3, "hash-3"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{d}"),
            ],
            &[10, 20, 30, 40],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 7,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 8,
                    page_index_after: 1,
                    snapshot: nested_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 29,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 15,
                    page_index_after: 2,
                    snapshot: early_exit_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 29,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 19,
                    page_index_after: 3,
                    snapshot: later_exit_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 33,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-33/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 24,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 14,
                    pdf_artifact_path: Utf8PathBuf::from("rev-33/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 0,
                        end_utf8: 29,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 15,
                    text_end_utf8: 18,
                    pdf_artifact_path: Utf8PathBuf::from("rev-33/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 29,
                        end_utf8: 41,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p3".to_string(),
                    index: 3,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-3".to_string(),
                    text_start_utf8: 19,
                    text_end_utf8: 24,
                    pdf_artifact_path: Utf8PathBuf::from("rev-33/pages/p3.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 41,
                        end_utf8: 56,
                    }],
                },
            ],
            output: "page0\nnested\npage2\npage3".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old trailer-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old trailer-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/parent.tex")],
            None,
        )
        .expect("plan")
        .expect("nested replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/parent.tex"))
                    && checkpoint.meta.output_start_utf8 == 19
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("later nested exit checkpoint");
        let earlier_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/parent.tex"))
                    && checkpoint.meta.output_start_utf8 == 15
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("earlier nested exit checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_ne!(plan.checkpoint_id, earlier_checkpoint_id);
        assert_eq!(
            plan.checkpoint.resume_path,
            Utf8PathBuf::from("sections/parent.tex")
        );
        assert_eq!(
            plan.checkpoint.continuation_stack,
            vec![VmReplayFrame {
                path: Utf8PathBuf::from("main.tex"),
                source_offset_utf8: 22,
            }]
        );
        assert_eq!(plan.checkpoint.source_offset_utf8, 29);
        assert_eq!(plan.start_page_index, 3);
        assert_eq!(plan.output_prefix, "page0\nnested\npage2\n");
    }

    #[test]
    fn shipout_replay_plan_prefers_later_source_boundary_for_same_continuation_stack() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/parent}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(
            root.join("sections/parent.tex"),
            "before \\input{sections/child} after-olX trailer-new",
        )
        .expect("write parent");
        fs::write(root.join("sections/child.tex"), "nested").expect("write child");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let nested_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{enter}");
        let earlier_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{earlier}");
        let later_source_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{later}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            41,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
                checkpoint_page("p3", 3, "hash-3"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{d}"),
            ],
            &[10, 20, 30, 40],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 7,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 8,
                    page_index_after: 1,
                    snapshot: nested_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 23,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 19,
                    page_index_after: 3,
                    snapshot: earlier_exit_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 29,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 15,
                    page_index_after: 2,
                    snapshot: later_source_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 41,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-41/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 24,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 14,
                    pdf_artifact_path: Utf8PathBuf::from("rev-41/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 0,
                        end_utf8: 29,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 15,
                    text_end_utf8: 18,
                    pdf_artifact_path: Utf8PathBuf::from("rev-41/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 29,
                        end_utf8: 41,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p3".to_string(),
                    index: 3,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-3".to_string(),
                    text_start_utf8: 19,
                    text_end_utf8: 24,
                    pdf_artifact_path: Utf8PathBuf::from("rev-41/pages/p3.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 41,
                        end_utf8: 56,
                    }],
                },
            ],
            output: "page0\nnested\npage2\npage3".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old trailer-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old trailer-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/parent.tex")],
            None,
        )
        .expect("plan")
        .expect("nested replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/parent.tex"))
                    && checkpoint.meta.source_offset_utf8 == 29
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("later source checkpoint");
        let later_output_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/parent.tex"))
                    && checkpoint.meta.output_start_utf8 == 19
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("later output checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_ne!(plan.checkpoint_id, later_output_checkpoint_id);
        assert_eq!(
            plan.checkpoint.resume_path,
            Utf8PathBuf::from("sections/parent.tex")
        );
        assert_eq!(
            plan.checkpoint.continuation_stack,
            vec![VmReplayFrame {
                path: Utf8PathBuf::from("main.tex"),
                source_offset_utf8: 22,
            }]
        );
        assert_eq!(plan.checkpoint.source_offset_utf8, 29);
        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.output_prefix, "page0\nnested\npa");
    }

    #[test]
    fn shipout_replay_plan_prefers_earlier_output_boundary_across_continuation_stacks() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/parent}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(
            root.join("sections/parent.tex"),
            "before \\input{sections/child} after-olX trailer-new",
        )
        .expect("write parent");
        fs::write(root.join("sections/child.tex"), "nested").expect("write child");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let nested_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{enter}");
        let later_output_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{later}");
        let earlier_output_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{earlier}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            42,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
                checkpoint_page("p3", 3, "hash-3"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{d}"),
            ],
            &[10, 20, 30, 40],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 7,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 8,
                    page_index_after: 1,
                    snapshot: nested_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 29,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 19,
                    page_index_after: 3,
                    snapshot: later_output_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 17,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 30,
                    }],
                    output_start_utf8: 15,
                    page_index_after: 2,
                    snapshot: earlier_output_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 42,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-42/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 24,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 14,
                    pdf_artifact_path: Utf8PathBuf::from("rev-42/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 0,
                        end_utf8: 29,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 15,
                    text_end_utf8: 18,
                    pdf_artifact_path: Utf8PathBuf::from("rev-42/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 29,
                        end_utf8: 41,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p3".to_string(),
                    index: 3,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-3".to_string(),
                    text_start_utf8: 19,
                    text_end_utf8: 24,
                    pdf_artifact_path: Utf8PathBuf::from("rev-42/pages/p3.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 41,
                        end_utf8: 56,
                    }],
                },
            ],
            output: "page0\nnested\npage2\npage3".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old trailer-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old trailer-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/parent.tex")],
            None,
        )
        .expect("plan")
        .expect("nested replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/parent.tex"))
                    && checkpoint.meta.output_start_utf8 == 15
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("earlier output checkpoint");
        let later_output_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/parent.tex"))
                    && checkpoint.meta.output_start_utf8 == 19
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("later output checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_ne!(plan.checkpoint_id, later_output_checkpoint_id);
        assert_eq!(
            plan.checkpoint.resume_path,
            Utf8PathBuf::from("sections/parent.tex")
        );
        assert_eq!(
            plan.checkpoint.continuation_stack,
            vec![VmReplayFrame {
                path: Utf8PathBuf::from("main.tex"),
                source_offset_utf8: 30,
            }]
        );
        assert_eq!(plan.checkpoint.source_offset_utf8, 17);
        assert_eq!(plan.start_page_index, 2);
        assert_eq!(plan.output_prefix, "page0\nnested\npa");
    }

    #[test]
    fn shipout_replay_plan_prefers_shipout_checkpoint_before_nested_child_output() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/parent}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(
            root.join("sections/parent.tex"),
            "befoXe \\input{sections/child} after-old",
        )
        .expect("write parent");
        fs::write(root.join("sections/child.tex"), "nested").expect("write child");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let nested_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{enter}");
        let nested_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{exit}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            31,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 7,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 8,
                    page_index_after: 1,
                    snapshot: nested_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 29,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 15,
                    page_index_after: 2,
                    snapshot: nested_exit_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 31,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-31/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 24,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 14,
                    pdf_artifact_path: Utf8PathBuf::from("rev-31/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 0,
                        end_utf8: 29,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 15,
                    text_end_utf8: 24,
                    pdf_artifact_path: Utf8PathBuf::from("rev-31/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 29,
                        end_utf8: 40,
                    }],
                },
            ],
            output: "page0\nnested\npage2".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/child.tex"),
                source_start_utf8: 0,
                source_end_utf8: "nested".len() as u32,
                output_start_utf8: 8,
                output_end_utf8: 14,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/parent.tex")],
            None,
        )
        .expect("plan")
        .expect("nested replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::Shipout
                    && checkpoint.meta.page_index_after == 1
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("page-1 shipout checkpoint");
        let nested_enter_checkpoint = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/parent.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("nested enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_ne!(plan.checkpoint_id, nested_enter_checkpoint);
        assert_eq!(plan.checkpoint.resume_path, Utf8PathBuf::from("main.tex"));
        assert_eq!(
            plan.checkpoint.continuation_stack,
            Vec::<VmReplayFrame>::new()
        );
        assert_eq!(plan.checkpoint.source_offset_utf8, 10);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\n");
    }

    #[test]
    fn shipout_replay_plan_prefers_nested_enter_checkpoint_for_changed_include_token() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(root.join("main.tex"), "\\input{sections/parent}").expect("write main");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(
            root.join("sections/parent.tex"),
            "before \\input{sectionS/child} after-old",
        )
        .expect("write parent");
        fs::write(root.join("sections/child.tex"), "nested").expect("write child");

        let mut interner = ControlSequenceInterner::new();
        let preamble_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{pre}");
        let nested_enter_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{enter}");
        let nested_exit_snapshot = compile_format_snapshot(&mut interner, r"\def\fmt{exit}");
        let bundle = build_checkpoint_bundle_with_snapshots(
            32,
            &preamble_snapshot,
            &preamble_key_for_source(r"\documentclass{article}"),
            0,
            &[
                checkpoint_page("p0", 0, "hash-0"),
                checkpoint_page("p1", 1, "hash-1"),
                checkpoint_page("p2", 2, "hash-2"),
            ],
            &[
                compile_format_snapshot(&mut interner, r"\def\fmt{a}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{b}"),
                compile_format_snapshot(&mut interner, r"\def\fmt{c}"),
            ],
            &[10, 20, 30],
            &[
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Enter,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 7,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 8,
                    page_index_after: 1,
                    snapshot: nested_enter_snapshot,
                },
                InputBoundaryCheckpoint {
                    kind: VmModuleCheckpointKind::Exit,
                    module_path: Utf8PathBuf::from("sections/child.tex"),
                    resume_path: Some(Utf8PathBuf::from("sections/parent.tex")),
                    source_offset_utf8: 29,
                    continuation_stack: vec![VmReplayFrame {
                        path: Utf8PathBuf::from("main.tex"),
                        source_offset_utf8: 22,
                    }],
                    output_start_utf8: 15,
                    page_index_after: 2,
                    snapshot: nested_exit_snapshot,
                },
            ],
        )
        .expect("bundle");
        let previous = PreviousInternalBuild {
            rev: 32,
            bundle,
            page_metadata: vec![
                PageArtifactMeta {
                    page_id: "p0".to_string(),
                    index: 0,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-0".to_string(),
                    text_start_utf8: 0,
                    text_end_utf8: 5,
                    pdf_artifact_path: Utf8PathBuf::from("rev-32/pages/p0.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("main.tex"),
                        start_utf8: 0,
                        end_utf8: 24,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p1".to_string(),
                    index: 1,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-1".to_string(),
                    text_start_utf8: 6,
                    text_end_utf8: 14,
                    pdf_artifact_path: Utf8PathBuf::from("rev-32/pages/p1.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 0,
                        end_utf8: 29,
                    }],
                },
                PageArtifactMeta {
                    page_id: "p2".to_string(),
                    index: 2,
                    line_count: 1,
                    width_pt: 612,
                    height_pt: 792,
                    natural_size_pt: None,
                    content_hash: "hash-2".to_string(),
                    text_start_utf8: 15,
                    text_end_utf8: 24,
                    pdf_artifact_path: Utf8PathBuf::from("rev-32/pages/p2.pdf"),
                    source_spans: vec![ArtifactSourceSpan {
                        file: Utf8PathBuf::from("sections/parent.tex"),
                        start_utf8: 29,
                        end_utf8: 40,
                    }],
                },
            ],
            output: "page0\nnested\npage2".to_string(),
            sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            executed_sources: BTreeMap::from([
                (
                    Utf8PathBuf::from("main.tex"),
                    "\\input{sections/parent}".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/parent.tex"),
                    "before \\input{sections/child} after-old".to_string(),
                ),
                (
                    Utf8PathBuf::from("sections/child.tex"),
                    "nested".to_string(),
                ),
            ]),
            rewrite_spans: BTreeMap::new(),
            module_traces: vec![StoredModuleTrace {
                path: Utf8PathBuf::from("sections/child.tex"),
                source_start_utf8: 0,
                source_end_utf8: "nested".len() as u32,
                output_start_utf8: 8,
                output_end_utf8: 14,
            }],
            module_checkpoints: vec![],
            semantic_aux: None,
            semantic_aux_payload: None,
            semantic_aux_concrete_payload: None,
        };

        let plan = select_shipout_replay_plan(
            &previous,
            &root,
            Utf8Path::new("main.tex"),
            &[Utf8PathBuf::from("sections/parent.tex")],
            None,
        )
        .expect("plan")
        .expect("nested replay plan");

        let expected_checkpoint_id = previous
            .bundle
            .checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.meta.kind == CheckpointKind::InputBoundary
                    && checkpoint.meta.input_boundary_kind == Some(VmModuleCheckpointKind::Enter)
                    && checkpoint.meta.resume_path.as_ref()
                        == Some(&Utf8PathBuf::from("sections/parent.tex"))
            })
            .map(|checkpoint| checkpoint.meta.checkpoint_id.clone())
            .expect("nested enter checkpoint");
        assert_eq!(plan.checkpoint_id, expected_checkpoint_id);
        assert_eq!(
            plan.checkpoint.resume_path,
            Utf8PathBuf::from("sections/parent.tex")
        );
        assert_eq!(
            plan.checkpoint.continuation_stack,
            vec![VmReplayFrame {
                path: Utf8PathBuf::from("main.tex"),
                source_offset_utf8: 22,
            }]
        );
        assert_eq!(plan.checkpoint.source_offset_utf8, 7);
        assert_eq!(plan.start_page_index, 1);
        assert_eq!(plan.output_prefix, "page0\nne");
    }

    #[test]
    fn plans_insert_before_unchanged_tail() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
            checkpoint_page("old-3", 3, "hash-3"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "inserted"),
            checkpoint_page("new-2", 2, "hash-1"),
            checkpoint_page("new-3", 3, "hash-2"),
            checkpoint_page("new-4", 4, "hash-3"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/2/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
            artifact("new-3", "/artifacts/rev/1/pages/new-3.pdf"),
            artifact("new-4", "/artifacts/rev/1/pages/new-4.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 1,
                current_page_start: 2,
                page_count: 3,
            }),
        );

        assert_eq!(
            ops,
            vec![PagePatchOp::InsertPage {
                index: 1,
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
            }]
        );
    }

    #[test]
    fn plans_insert_before_unchanged_tail_preserves_missing_svg_url() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "inserted"),
            checkpoint_page("new-2", 2, "hash-1"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            PagePreviewArtifact {
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            },
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 1,
                current_page_start: 2,
                page_count: 1,
            }),
        );

        assert_eq!(
            ops,
            vec![PagePatchOp::InsertPage {
                index: 1,
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            }]
        );
    }

    #[test]
    fn plans_no_ops_before_unchanged_tail_when_prefixes_are_identical() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
            checkpoint_page("old-3", 3, "hash-3"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "hash-1"),
            checkpoint_page("new-2", 2, "hash-2"),
            checkpoint_page("new-3", 3, "hash-3"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/1/pages/new-1.pdf"),
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
            artifact("new-3", "/artifacts/rev/1/pages/new-3.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 2,
                current_page_start: 2,
                page_count: 2,
            }),
        );

        assert!(ops.is_empty());
    }

    #[test]
    fn plans_replace_before_unchanged_tail() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
            checkpoint_page("old-3", 3, "hash-3"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "changed"),
            checkpoint_page("new-2", 2, "hash-2"),
            checkpoint_page("new-3", 3, "hash-3"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
            artifact("new-3", "/artifacts/rev/1/pages/new-3.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 2,
                current_page_start: 2,
                page_count: 2,
            }),
        );

        assert_eq!(
            ops,
            vec![PagePatchOp::ReplacePage {
                index: 1,
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
            }]
        );
    }

    #[test]
    fn plans_replace_before_unchanged_tail_preserves_missing_svg_url() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "changed"),
            checkpoint_page("new-2", 2, "hash-2"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            PagePreviewArtifact {
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            },
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 2,
                current_page_start: 2,
                page_count: 1,
            }),
        );

        assert_eq!(
            ops,
            vec![PagePatchOp::ReplacePage {
                index: 1,
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            }]
        );
    }

    #[test]
    fn plans_replace_all_before_unchanged_tail() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
            checkpoint_page("old-3", 3, "hash-3"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "changed-0"),
            checkpoint_page("new-1", 1, "changed-1"),
            checkpoint_page("new-2", 2, "hash-2"),
            checkpoint_page("new-3", 3, "hash-3"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/2/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
            artifact("new-3", "/artifacts/rev/1/pages/new-3.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 2,
                current_page_start: 2,
                page_count: 2,
            }),
        );

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 0,
                    page_id: "new-0".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-0.svg".to_string()),
                },
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
                },
            ]
        );
    }

    #[test]
    fn plans_replace_all_before_unchanged_tail_preserve_missing_svg_urls() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
            checkpoint_page("old-3", 3, "hash-3"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "changed-0"),
            checkpoint_page("new-1", 1, "changed-1"),
            checkpoint_page("new-2", 2, "hash-2"),
            checkpoint_page("new-3", 3, "hash-3"),
        ];
        let artifacts = vec![
            PagePreviewArtifact {
                page_id: "new-0".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                svg_url: None,
            },
            PagePreviewArtifact {
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            },
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
            artifact("new-3", "/artifacts/rev/1/pages/new-3.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 2,
                current_page_start: 2,
                page_count: 2,
            }),
        );

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 0,
                    page_id: "new-0".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                    svg_url: None,
                },
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: None,
                },
            ]
        );
    }

    #[test]
    fn plans_delete_before_unchanged_tail() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
            checkpoint_page("old-3", 3, "hash-3"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "hash-2"),
            checkpoint_page("new-2", 2, "hash-3"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/1/pages/new-1.pdf"),
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 2,
                current_page_start: 1,
                page_count: 2,
            }),
        );

        assert_eq!(ops, vec![PagePatchOp::DeletePage { index: 1 }]);
    }

    #[test]
    fn plans_replace_and_delete_before_unchanged_tail() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
            checkpoint_page("old-3", 3, "hash-3"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "changed"),
            checkpoint_page("new-2", 2, "hash-3"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 3,
                current_page_start: 2,
                page_count: 1,
            }),
        );

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
                },
                PagePatchOp::DeletePage { index: 2 },
            ]
        );
    }

    #[test]
    fn plans_replace_and_delete_before_unchanged_tail_preserve_missing_svg_url() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
            checkpoint_page("old-3", 3, "hash-3"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "changed"),
            checkpoint_page("new-2", 2, "hash-3"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            PagePreviewArtifact {
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            },
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 3,
                current_page_start: 2,
                page_count: 1,
            }),
        );

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: None,
                },
                PagePatchOp::DeletePage { index: 2 },
            ]
        );
    }

    #[test]
    fn plans_replace_and_insert_before_unchanged_tail() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
            checkpoint_page("old-3", 3, "hash-3"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "changed"),
            checkpoint_page("new-2", 2, "inserted"),
            checkpoint_page("new-3", 3, "hash-2"),
            checkpoint_page("new-4", 4, "hash-3"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
            artifact("new-2", "/artifacts/rev/2/pages/new-2.pdf"),
            artifact("new-3", "/artifacts/rev/1/pages/new-3.pdf"),
            artifact("new-4", "/artifacts/rev/1/pages/new-4.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 2,
                current_page_start: 3,
                page_count: 2,
            }),
        );

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
                },
                PagePatchOp::InsertPage {
                    index: 2,
                    page_id: "new-2".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-2.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-2.svg".to_string()),
                },
            ]
        );
    }

    #[test]
    fn plans_replace_and_insert_before_unchanged_tail_preserve_missing_svg_urls() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
            checkpoint_page("old-3", 3, "hash-3"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "changed"),
            checkpoint_page("new-2", 2, "inserted"),
            checkpoint_page("new-3", 3, "hash-2"),
            checkpoint_page("new-4", 4, "hash-3"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            PagePreviewArtifact {
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            },
            PagePreviewArtifact {
                page_id: "new-2".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-2.pdf".to_string(),
                svg_url: None,
            },
            artifact("new-3", "/artifacts/rev/1/pages/new-3.pdf"),
            artifact("new-4", "/artifacts/rev/1/pages/new-4.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 2,
                current_page_start: 3,
                page_count: 2,
            }),
        );

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: None,
                },
                PagePatchOp::InsertPage {
                    index: 2,
                    page_id: "new-2".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-2.pdf".to_string(),
                    svg_url: None,
                },
            ]
        );
    }

    #[test]
    fn plans_delete_prefix_before_unchanged_tail_with_zero_overlap() {
        let previous = vec![
            checkpoint_page("old-0", 0, "delete-0"),
            checkpoint_page("old-1", 1, "delete-1"),
            checkpoint_page("old-2", 2, "tail-0"),
            checkpoint_page("old-3", 3, "tail-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "tail-0"),
            checkpoint_page("new-1", 1, "tail-1"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/1/pages/new-1.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 2,
                current_page_start: 0,
                page_count: 2,
            }),
        );

        assert_eq!(
            ops,
            vec![
                PagePatchOp::DeletePage { index: 1 },
                PagePatchOp::DeletePage { index: 0 }
            ]
        );
    }

    #[test]
    fn plans_insert_prefix_before_unchanged_tail_with_zero_overlap() {
        let previous = vec![
            checkpoint_page("old-0", 0, "tail-0"),
            checkpoint_page("old-1", 1, "tail-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "insert-0"),
            checkpoint_page("new-1", 1, "insert-1"),
            checkpoint_page("new-2", 2, "tail-0"),
            checkpoint_page("new-3", 3, "tail-1"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/2/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
            artifact("new-3", "/artifacts/rev/1/pages/new-3.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 0,
                current_page_start: 2,
                page_count: 2,
            }),
        );

        assert_eq!(
            ops,
            vec![
                PagePatchOp::InsertPage {
                    index: 0,
                    page_id: "new-0".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-0.svg".to_string()),
                },
                PagePatchOp::InsertPage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
                },
            ]
        );
    }

    #[test]
    fn plans_insert_prefix_before_unchanged_tail_with_zero_overlap_preserves_missing_svg_url() {
        let previous = vec![
            checkpoint_page("old-0", 0, "tail-0"),
            checkpoint_page("old-1", 1, "tail-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "insert-0"),
            checkpoint_page("new-1", 1, "insert-1"),
            checkpoint_page("new-2", 2, "tail-0"),
            checkpoint_page("new-3", 3, "tail-1"),
        ];
        let artifacts = vec![
            PagePreviewArtifact {
                page_id: "new-0".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                svg_url: None,
            },
            PagePreviewArtifact {
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            },
            artifact("new-2", "/artifacts/rev/1/pages/new-2.pdf"),
            artifact("new-3", "/artifacts/rev/1/pages/new-3.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 0,
                current_page_start: 2,
                page_count: 2,
            }),
        );

        assert_eq!(
            ops,
            vec![
                PagePatchOp::InsertPage {
                    index: 0,
                    page_id: "new-0".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                    svg_url: None,
                },
                PagePatchOp::InsertPage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: None,
                },
            ]
        );
    }

    #[test]
    fn plans_emit_no_ops_when_unchanged_tail_covers_all_pages() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "hash-1"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/2/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
        ];

        let ops = plan_page_patches(
            &previous,
            &current,
            &artifacts,
            Some(&UnchangedTail {
                previous_rev: 1,
                resume_checkpoint_id: "cp1".to_string(),
                previous_page_start: 0,
                current_page_start: 0,
                page_count: 2,
            }),
        );

        assert!(ops.is_empty());
    }

    #[test]
    fn plans_insert_without_tail_alignment() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "hash-1"),
            checkpoint_page("new-2", 2, "hash-2"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/1/pages/new-1.pdf"),
            artifact("new-2", "/artifacts/rev/2/pages/new-2.pdf"),
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![PagePatchOp::InsertPage {
                index: 2,
                page_id: "new-2".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-2.pdf".to_string(),
                svg_url: Some("/artifacts/rev/2/pages/new-2.svg".to_string()),
            }]
        );
    }

    #[test]
    fn plans_insert_without_tail_alignment_preserves_missing_svg_url() {
        let previous = vec![checkpoint_page("old-0", 0, "hash-0")];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "hash-1"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            PagePreviewArtifact {
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            },
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![PagePatchOp::InsertPage {
                index: 1,
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            }]
        );
    }

    #[test]
    fn plans_no_ops_without_tail_alignment_when_pages_are_identical() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "hash-1"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/1/pages/new-1.pdf"),
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert!(ops.is_empty());
    }

    #[test]
    fn plans_no_ops_when_both_documents_are_empty() {
        let previous = vec![];
        let current = vec![];
        let artifacts = vec![];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert!(ops.is_empty());
    }

    #[test]
    fn plans_insert_all_pages_when_previous_document_is_empty() {
        let previous = vec![];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "hash-1"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/2/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![
                PagePatchOp::InsertPage {
                    index: 0,
                    page_id: "new-0".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-0.svg".to_string()),
                },
                PagePatchOp::InsertPage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
                },
            ]
        );
    }

    #[test]
    fn plans_insert_all_pages_when_previous_document_is_empty_preserve_missing_svg_urls() {
        let previous = vec![];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "hash-1"),
        ];
        let artifacts = vec![
            PagePreviewArtifact {
                page_id: "new-0".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                svg_url: None,
            },
            PagePreviewArtifact {
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            },
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![
                PagePatchOp::InsertPage {
                    index: 0,
                    page_id: "new-0".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                    svg_url: None,
                },
                PagePatchOp::InsertPage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: None,
                },
            ]
        );
    }

    #[test]
    fn plans_delete_all_pages_when_current_document_is_empty() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
        ];
        let current = vec![];
        let artifacts = vec![];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![
                PagePatchOp::DeletePage { index: 1 },
                PagePatchOp::DeletePage { index: 0 }
            ]
        );
    }

    #[test]
    fn plans_delete_without_tail_alignment() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "hash-1"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/1/pages/new-1.pdf"),
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(ops, vec![PagePatchOp::DeletePage { index: 2 }]);
    }

    #[test]
    fn plans_replace_without_tail_alignment() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "changed"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![PagePatchOp::ReplacePage {
                index: 1,
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
            }]
        );
    }

    #[test]
    fn plans_replace_without_tail_alignment_preserves_missing_svg_url() {
        let previous = vec![checkpoint_page("old-0", 0, "hash-0")];
        let current = vec![checkpoint_page("new-0", 0, "changed")];
        let artifacts = vec![PagePreviewArtifact {
            page_id: "new-0".to_string(),
            pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
            svg_url: None,
        }];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![PagePatchOp::ReplacePage {
                index: 0,
                page_id: "new-0".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                svg_url: None,
            }]
        );
    }

    #[test]
    fn plans_replace_all_without_tail_alignment() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "changed-0"),
            checkpoint_page("new-1", 1, "changed-1"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/2/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 0,
                    page_id: "new-0".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-0.svg".to_string()),
                },
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
                },
            ]
        );
    }

    #[test]
    fn plans_replace_all_without_tail_alignment_preserve_missing_svg_urls() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "changed-0"),
            checkpoint_page("new-1", 1, "changed-1"),
        ];
        let artifacts = vec![
            PagePreviewArtifact {
                page_id: "new-0".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                svg_url: None,
            },
            PagePreviewArtifact {
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            },
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 0,
                    page_id: "new-0".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                    svg_url: None,
                },
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: None,
                },
            ]
        );
    }

    #[test]
    fn plans_replace_and_delete_without_tail_alignment() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "changed"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
                },
                PagePatchOp::DeletePage { index: 2 },
            ]
        );
    }

    #[test]
    fn plans_replace_and_delete_without_tail_alignment_preserve_missing_svg_url() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
            checkpoint_page("old-2", 2, "hash-2"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "changed"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            PagePreviewArtifact {
                page_id: "new-1".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                svg_url: None,
            },
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: None,
                },
                PagePatchOp::DeletePage { index: 2 },
            ]
        );
    }

    #[test]
    fn plans_replace_and_insert_without_tail_alignment() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "hash-0"),
            checkpoint_page("new-1", 1, "changed"),
            checkpoint_page("new-2", 2, "hash-2"),
        ];
        let artifacts = vec![
            artifact("new-0", "/artifacts/rev/1/pages/new-0.pdf"),
            artifact("new-1", "/artifacts/rev/2/pages/new-1.pdf"),
            artifact("new-2", "/artifacts/rev/2/pages/new-2.pdf"),
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 1,
                    page_id: "new-1".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-1.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-1.svg".to_string()),
                },
                PagePatchOp::InsertPage {
                    index: 2,
                    page_id: "new-2".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-2.pdf".to_string(),
                    svg_url: Some("/artifacts/rev/2/pages/new-2.svg".to_string()),
                },
            ]
        );
    }

    #[test]
    fn plans_replace_and_insert_without_tail_alignment_preserve_missing_svg_urls() {
        let previous = vec![
            checkpoint_page("old-0", 0, "hash-0"),
            checkpoint_page("old-1", 1, "hash-1"),
        ];
        let current = vec![
            checkpoint_page("new-0", 0, "changed"),
            checkpoint_page("new-1", 1, "hash-1"),
            checkpoint_page("new-2", 2, "inserted"),
        ];
        let artifacts = vec![
            PagePreviewArtifact {
                page_id: "new-0".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                svg_url: None,
            },
            artifact("new-1", "/artifacts/rev/1/pages/new-1.pdf"),
            PagePreviewArtifact {
                page_id: "new-2".to_string(),
                pdf_url: "/artifacts/rev/2/pages/new-2.pdf".to_string(),
                svg_url: None,
            },
        ];

        let ops = plan_page_patches(&previous, &current, &artifacts, None);

        assert_eq!(
            ops,
            vec![
                PagePatchOp::ReplacePage {
                    index: 0,
                    page_id: "new-0".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-0.pdf".to_string(),
                    svg_url: None,
                },
                PagePatchOp::InsertPage {
                    index: 2,
                    page_id: "new-2".to_string(),
                    pdf_url: "/artifacts/rev/2/pages/new-2.pdf".to_string(),
                    svg_url: None,
                },
            ]
        );
    }

    fn checkpoint_page(page_id: &str, index: usize, content_hash: &str) -> CheckpointPage {
        CheckpointPage {
            page_id: page_id.to_string(),
            index,
            content_hash: content_hash.to_string(),
            text_start_utf8: (index * 10) as u32,
            text_end_utf8: (index * 10 + 10) as u32,
        }
    }

    fn artifact(page_id: &str, pdf_url: &str) -> PagePreviewArtifact {
        PagePreviewArtifact {
            page_id: page_id.to_string(),
            pdf_url: pdf_url.to_string(),
            svg_url: Some(
                pdf_url
                    .replace("/pages/", "/pages/")
                    .replace(".pdf", ".svg"),
            ),
        }
    }
}
