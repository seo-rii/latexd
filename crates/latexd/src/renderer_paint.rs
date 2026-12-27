//! In-memory paint evidence for the single-page PDFs produced by the internal
//! compiler. Losing evidence (including on restart) always means a cold tile
//! lookup or a match on the original whole-page identity.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use tex_render_gs::{PageRenderInput, Rect};
use tex_render_model::{DrawOp, FontFamilyRequest, FontSeries, FontShape, PageDisplayList};

use crate::RENDER_SESSION_ATTACHED_PAGE_BUDGET;

// At most 48 * 2048 * 64 bytes of operation data per driver. Do not retain the
// source, text, glyphs, display lists or PDFs in a second cache.
const MAX_OPS: usize = 2048;
const MAX_COORD: f32 = 32_768.0;
const EDGE_PADDING_PX: f64 = 4.0;

#[derive(Debug, Clone, Default)]
pub(super) struct TilePaintCache(Arc<Mutex<VecDeque<Arc<PagePaint>>>>);

#[derive(Debug)]
pub(super) struct PagePaint {
    path: blake3::Hash,
    content: blake3::Hash,
    size: [u32; 2],
    marks: Vec<Mark>,
}

#[derive(Debug)]
struct Mark {
    bounds: [f64; 4],
    digest: blake3::Hash,
}

impl TilePaintCache {
    pub fn record(&self, pdf_path: &str, page: &PageDisplayList) {
        let path = blake3::hash(pdf_path.as_bytes());
        let paint = PagePaint::capture(path, page);
        let mut entries = self.0.lock().unwrap_or_else(|err| err.into_inner());
        // An unsupported replacement must also retire any old index.
        entries.retain(|entry| entry.path != path);
        if let Some(paint) = paint {
            if entries.len() == RENDER_SESSION_ATTACHED_PAGE_BUDGET {
                entries.pop_front();
            }
            entries.push_back(Arc::new(paint));
        }
    }

    pub fn lookup(&self, page: &PageRenderInput) -> Option<Arc<PagePaint>> {
        if page.natural_size_pt.is_some() || page.content_hash.is_empty() {
            return None;
        }
        let path = blake3::hash(page.pdf_path.as_bytes());
        let content = blake3::hash(page.content_hash.as_bytes());
        let entries = self.0.lock().ok()?;
        entries
            .iter()
            .rev()
            .find(|entry| {
                entry.path == path
                    && entry.content == content
                    && entry.size == [page.width_px, page.height_px]
            })
            .cloned()
    }
}

impl PagePaint {
    fn capture(path: blake3::Hash, page: &PageDisplayList) -> Option<Self> {
        let dimensions = [page.width_pt, page.height_pt];
        if page.content_hash.is_empty()
            || page.ops.len() > MAX_OPS
            || !dimensions
                .iter()
                .all(|v| (1.0..=MAX_COORD).contains(v) && v.fract() == 0.0)
        {
            return None;
        }
        let mut marks = Vec::with_capacity(page.ops.len());
        let valid_rect = |rect: &tex_render_model::Rect| {
            [rect.x, rect.y, rect.width, rect.height]
                .iter()
                .all(|v| v.abs() <= MAX_COORD)
                && rect.width >= 0.0
                && rect.height >= 0.0
        };
        let whole = [
            0.0,
            0.0,
            f64::from(page.width_pt),
            f64::from(page.height_pt),
        ];
        for op in &page.ops {
            let mut hash = blake3::Hasher::new();
            let bounds = match op {
                DrawOp::Rule(rect) => {
                    if !valid_rect(rect) {
                        return None;
                    }
                    hash.update(b"rule");
                    serde_json::to_writer(&mut hash, rect).ok()?;
                    let [x, y, w, h] = [rect.x, rect.y, rect.width, rect.height];
                    [x, y, x + w, y + h].map(f64::from)
                }
                DrawOp::TextRun(run) => {
                    if !(run.size_pt > 0.0
                        && run.size_pt <= MAX_COORD
                        && run.origin.x.abs() <= MAX_COORD
                        && run.origin.y.abs() <= MAX_COORD)
                    {
                        return None;
                    }
                    hash.update(b"text");
                    serde_json::to_writer(
                        &mut hash,
                        &(
                            run.origin,
                            &run.text,
                            &run.font,
                            run.size_pt,
                            &run.resolved_font,
                            &run.glyphs,
                            &run.clusters,
                        ),
                    )
                    .ok()?;
                    // Only the bundled Type 1 faces selected by tex-pdf get
                    // a local band. Its fresh upright Tm fixes the baseline.
                    // cmex10 descends to -2.96 em. Estimated advances cannot
                    // bound ink, so include the full line and four em above
                    // and below. System font substitutions affect every tile.
                    let bundled = matches!(
                        (&run.font.family, run.font.series, run.font.shape),
                        (
                            FontFamilyRequest::Serif,
                            FontSeries::Regular,
                            FontShape::Upright
                        ) | (FontFamilyRequest::Math, FontSeries::Regular, _)
                            | (FontFamilyRequest::MathExtension, _, _)
                    );
                    if bundled {
                        let y = f64::from(run.origin.y);
                        let radius = 4.0 * f64::from(run.size_pt);
                        [0.0, y - radius, whole[2], y + radius]
                    } else {
                        whole
                    }
                }
                // State operations must appear in order even when their
                // rectangle doesn't touch this tile (it may clip a later mark).
                DrawOp::ClipRect(rect) if !valid_rect(rect) => return None,
                DrawOp::LinkAnnotation(link) if !valid_rect(&link.rect) => return None,
                DrawOp::Save
                | DrawOp::Restore
                | DrawOp::ClipRect(_)
                | DrawOp::LinkAnnotation(_) => {
                    serde_json::to_writer(&mut hash, op).ok()?;
                    whole
                }
                DrawOp::NamedDestination(_) => continue,
                // Forms, opacity, rotation and SVG may paint outside their box.
                DrawOp::Image(_) => return None,
            };
            marks.push(Mark {
                bounds,
                digest: hash.finalize(),
            });
        }
        Some(Self {
            path,
            content: blake3::hash(page.content_hash.as_bytes()),
            size: dimensions.map(|v| v as u32),
            marks,
        })
    }

    pub fn digest(&self, bucket: u16, rect: &Rect) -> [u8; 32] {
        let scale = f64::from(bucket) / 100.0;
        let x = f64::from(rect.x);
        let y = f64::from(rect.y);
        let right = x + f64::from(rect.width) + EDGE_PADDING_PX;
        let bottom = y + f64::from(rect.height) + EDGE_PADDING_PX;
        let mut hash = blake3::Hasher::new();
        for dimension in self.size {
            hash.update(&dimension.to_le_bytes());
        }
        for mark in &self.marks {
            let [x0, y0, x1, y1] = mark.bounds;
            if x0 * scale <= right
                && x1 * scale >= x - EDGE_PADDING_PX
                && y0 * scale <= bottom
                && y1 * scale >= y - EDGE_PADDING_PX
            {
                hash.update(mark.digest.as_bytes());
            }
        }
        *hash.finalize().as_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        TileRendererConfig,
        compiler::{CompileRequest, CompilerDriver},
        render_session_tile_cache_key,
        renderer_cache::{SessionTileCache, TILE_CACHE_BYTE_BUDGET},
        tests::{render_tiles_with_session, renderer_tile_test_state},
    };
    use tex_render_gs::{CliRenderer, MockRenderer, Renderer};
    use tex_render_model::{
        FontFamilyRequest, FontRequest, FontRole, FontSeries, FontShape, ImageRotation, Point,
        PositionedGlyph, PositionedImage, PositionedTextRun, Rect as BoxPt, SourceProvenance,
    };

    fn input() -> PageRenderInput {
        PageRenderInput {
            page_id: "same".into(),
            revision: 1,
            content_hash: "before".into(),
            width_px: 612,
            height_px: 792,
            natural_size_pt: None,
            pdf_path: "rev-1/pages/same.pdf".into(),
        }
    }

    fn rule(x: f32, y: f32) -> BoxPt {
        BoxPt {
            x,
            y,
            width: 6.0,
            height: 8.0,
        }
    }

    fn tile(y: u32) -> Rect {
        Rect {
            x: 0,
            y,
            width: 256,
            height: 256,
        }
    }

    fn list(ops: Vec<DrawOp>) -> PageDisplayList {
        PageDisplayList {
            page_id: "same".into(),
            content_hash: "before".into(),
            width_pt: 612.0,
            height_pt: 792.0,
            source_spans: vec![],
            ops,
        }
    }

    fn digest(ops: Vec<DrawOp>, bucket: u16) -> [u8; 32] {
        PagePaint::capture(blake3::hash(b"path"), &list(ops))
            .unwrap()
            .digest(bucket, &tile(0))
    }

    #[test]
    fn zoom_padding_clip_and_operation_order_affect_tile_paint() {
        let near = DrawOp::Rule(rule(129.5, 18.0));
        let distant = DrawOp::Rule(rule(131.0, 18.0));
        assert_ne!(digest(vec![near.clone()], 200), digest(vec![], 200));
        assert_eq!(digest(vec![distant.clone()], 200), digest(vec![], 200));
        assert_ne!(digest(vec![distant.clone()], 100), digest(vec![], 100));
        assert_ne!(
            digest(vec![near.clone(), distant.clone()], 100),
            digest(vec![distant, near.clone()], 100)
        );
        let clip = DrawOp::ClipRect(rule(400.0, 700.0));
        assert_ne!(
            digest(vec![clip.clone(), near.clone()], 100),
            digest(vec![near, clip], 100)
        );
    }

    #[test]
    fn text_hash_ignores_source_offsets_but_includes_font_glyphs_and_overhang() {
        let mut run = PositionedTextRun {
            origin: Point { x: 256.1, y: 268.0 },
            text: "Q".into(),
            font: FontRequest {
                family: FontFamilyRequest::Serif,
                series: FontSeries::Regular,
                shape: FontShape::Upright,
                size_pt: 12.0,
                role: FontRole::Body,
            },
            size_pt: 12.0,
            approximate_advance_pt: 1.0,
            resolved_font: None,
            glyphs: None,
            clusters: None,
            source: SourceProvenance::file("main.tex", 0, 1),
        };
        let key = |run: &PositionedTextRun| digest(vec![DrawOp::TextRun(run.clone())], 100);
        let initial = key(&run);
        assert_ne!(initial, digest(vec![], 100));
        run.source = SourceProvenance::file("other.tex", 50, 51);
        assert_eq!(initial, key(&run));
        run.font.shape = FontShape::Italic;
        let italic = key(&run);
        assert_ne!(initial, italic);
        run.glyphs = Some(vec![PositionedGlyph {
            glyph_id: 2,
            advance_pt: 5.0,
            offset: Point { x: 0.0, y: 0.0 },
        }]);
        assert_ne!(italic, key(&run));
        run.origin.y = 700.0;
        run.font.family = FontFamilyRequest::MathExtension;
        assert_eq!(key(&run), digest(vec![], 100));
        run.font.family = FontFamilyRequest::Named("times".into());
        assert_ne!(key(&run), digest(vec![], 100));
    }

    #[test]
    fn missing_stale_external_and_unbounded_paint_use_whole_page_fallback() {
        let cache = TilePaintCache::default();
        let mut page = input();
        let mut data = list(vec![DrawOp::Rule(rule(20.0, 350.0))]);
        cache.record(&page.pdf_path, &data);
        assert!(cache.lookup(&page).is_some());
        assert!(TilePaintCache::default().lookup(&page).is_none());
        page.natural_size_pt = Some([612.0, 792.0]);
        assert!(cache.lookup(&page).is_none());
        page.natural_size_pt = None;
        page.width_px += 1;
        assert!(cache.lookup(&page).is_none());
        page = input();
        page.content_hash = "edited".into();
        assert!(cache.lookup(&page).is_none());
        page = input();
        data.ops.push(DrawOp::Image(PositionedImage {
            rect: rule(400.0, 350.0),
            asset_ref: "plot.pdf".into(),
            asset_format: None,
            page_selection: None,
            asset_hash: None,
            natural_width_pt: None,
            natural_height_pt: None,
            crop: None,
            scale: None,
            rotation: Some(ImageRotation {
                angle_degrees: 90.0,
                origin: None,
            }),
            diagnostic: None,
            source: SourceProvenance::file("main.tex", 0, 1),
        }));
        cache.record(&page.pdf_path, &data);
        assert!(cache.lookup(&page).is_none());
        data.ops = vec![DrawOp::Rule(rule(f32::NAN, 0.0))];
        cache.record(&page.pdf_path, &data);
        assert!(cache.lookup(&page).is_none());
        data.ops = vec![DrawOp::ClipRect(rule(0.0, f32::INFINITY))];
        cache.record(&page.pdf_path, &data);
        assert!(cache.lookup(&page).is_none());
        data.ops = vec![DrawOp::Save; MAX_OPS + 1];
        cache.record(&page.pdf_path, &data);
        assert!(cache.lookup(&page).is_none());
        for i in 0..=RENDER_SESSION_ATTACHED_PAGE_BUDGET {
            cache.record(&format!("{i}.pdf"), &list(vec![]));
        }
        page.pdf_path = "0.pdf".into();
        assert!(cache.lookup(&page).is_none());
        page.pdf_path = "1.pdf".into();
        assert!(cache.lookup(&page).is_some());
        assert!(
            CompilerDriver::new(None, vec![])
                .with_tile_paint(&TileRendererConfig::Mock)
                .tile_paint
                .is_none()
        );
    }

    #[test]
    fn reused_pixels_get_new_digest_even_when_page_id_survives() {
        let metrics = crate::RenderSessionMetrics::default();
        let mut cache = SessionTileCache::new(&metrics, TILE_CACHE_BYTE_BUDGET);
        let mut page = input();
        let key = |page: &PageRenderInput, y| {
            let paint = PagePaint::capture(
                blake3::hash(b"path"),
                &list(vec![DrawOp::Rule(rule(1.0, y))]),
            )
            .unwrap();
            render_session_tile_cache_key(page, 1.0, &tile(0), Some(&paint))
        };
        let image = MockRenderer
            .render_tiles(&page, 1.0, &[tile(0)])
            .unwrap()
            .remove(0);
        cache.insert(key(&page, 500.0), image);
        page.content_hash = "after".into();
        page.revision += 1;
        assert!(cache.get(&key(&page, 12.0)).is_none());
        let reused = cache.get(&key(&page, 510.0)).unwrap();
        assert_eq!(
            reused.key,
            tex_render_gs::tile_key("same", "after", 100, 0, 0)
        );
        cache.forget_revision(1);
        assert_eq!(cache.keys().count(), 1);
    }

    #[tokio::test]
    async fn partial_edit_reuses_an_unchanged_inked_tile_and_matches_fresh_ghostscript() {
        let program = which::which("gs");
        let renderer = TileRendererConfig::GsCli {
            program: program
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        };
        let (_dir, mut state) = renderer_tile_test_state(renderer.clone());
        Arc::get_mut(&mut state).unwrap().compiler =
            CompilerDriver::new(Some("internal".into()), vec![])
                .with_tile_paint(&renderer)
                .with_preview_artifacts();
        let mut pages = Vec::new();
        for (rev, label) in [(1, "Alpha"), (2, "Bravo")] {
            let source = format!(
                "\\documentclass{{article}}\n\\begin{{document}}\n{label}\n\n{}\\end{{document}}",
                "Stable line.\n\n".repeat(24)
            );
            std::fs::write(state.root.join("main.tex"), source).unwrap();
            let request = CompileRequest {
                root: state.root.clone(),
                build_root: state.build_root.clone(),
                manifest: tex_world::ProjectManifest::discover(&state.root).unwrap(),
                toplevel: "main.tex".into(),
                rev,
                changed_files: vec!["main.tex".into()],
            };
            let outcome = state
                .compiler
                .compile_for_preview(request, 0)
                .await
                .unwrap();
            let page = crate::page_input_from_metadata(
                &state.build_root,
                rev,
                outcome.renderer_page_metadata[0].clone(),
            );
            let paint = state
                .compiler
                .tile_paint
                .as_ref()
                .unwrap()
                .lookup(&page)
                .unwrap();
            pages.push((page, paint));
        }
        let (before, a) = &pages[0];
        let (after, b) = &pages[1];
        assert_ne!(before.content_hash, after.content_hash);
        assert_ne!(a.digest(100, &tile(0)), b.digest(100, &tile(0)));
        assert_eq!(a.digest(100, &tile(256)), b.digest(100, &tile(256)));
        let Ok(program) = program else { return };
        let first = render_tiles_with_session(&state, before, 1.0, vec![tile(0), tile(256)]).await;
        let rects = vec![tile(256), tile(0), tile(256)];
        let next = render_tiles_with_session(&state, after, 1.0, rects.clone()).await;
        let mut fresh = CliRenderer {
            program: program.display().to_string(),
        };
        let full = fresh.render_full_page(after, 1.0).unwrap();
        let expected = tex_render_gs::crop_tiles_from_full(after, 1.0, &rects, &full).unwrap();
        assert!(next == expected, "partial edit differs from a fresh raster");
        assert!(first[0].image != next[1].image);
        assert!(
            first[1]
                .image
                .rgba
                .chunks_exact(4)
                .any(|pixel| pixel[3] > 0 && pixel[0] < 128)
        );
        let snapshot = crate::render_session_metrics_snapshot(&state).await;
        assert_eq!(snapshot.full_page_raster.tiles_sliced, 3);
    }

    #[tokio::test]
    async fn oversized_partial_edit_only_rasterizes_the_changed_region() {
        let Ok(program) = which::which("gs") else {
            return;
        };
        let renderer = TileRendererConfig::GsCli {
            program: program.display().to_string(),
        };
        let (_dir, mut state) = renderer_tile_test_state(renderer.clone());
        Arc::get_mut(&mut state).unwrap().compiler =
            CompilerDriver::new(Some("internal".into()), vec![]).with_tile_paint(&renderer);
        let paint = state.compiler.tile_paint.as_ref().unwrap();
        let make_page = |revision, x| {
            let mut page = input();
            page.revision = revision;
            page.content_hash = format!("paint-{revision}");
            page.pdf_path = state.root.join(format!("r{revision}.pdf")).to_string();
            let mut display = list(vec![
                DrawOp::Rule(rule(x, 72.0)),
                DrawOp::Rule(rule(456.0, 520.0)),
            ]);
            display.content_hash = page.content_hash.clone();
            let pdf = tex_pdf::render_display_list_pdf(std::slice::from_ref(&display));
            std::fs::write(&page.pdf_path, pdf).unwrap();
            paint.record(&page.pdf_path, &display);
            page
        };
        let before = make_page(1, 72.0);
        let after = make_page(2, 88.0);
        let upper = Rect {
            x: 512,
            ..tile(512)
        };
        let lower = Rect {
            x: 3584,
            ..tile(4096)
        };
        let first =
            render_tiles_with_session(&state, &before, 8.0, vec![upper.clone(), lower.clone()])
                .await;
        let next = render_tiles_with_session(&state, &after, 8.0, vec![lower, upper]).await;
        assert!(next[0].image == first[1].image);
        assert!(next[1].image != first[0].image);
        assert_eq!(
            next[0].key,
            tex_render_gs::tile_key("same", "paint-2", 800, 14, 16)
        );
        let snapshot = crate::render_session_metrics_snapshot(&state).await;
        assert_eq!(snapshot.full_page_raster.entries, 0);
        assert_eq!(snapshot.full_page_raster.region_invocations, 3);
        assert_eq!(
            snapshot.full_page_raster.region_pixels_rasterized,
            3 * 260 * 260
        );
    }
}
