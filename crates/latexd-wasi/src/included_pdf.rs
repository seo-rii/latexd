use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use tex_render_model::{
    EventProducer, GraphicAssetDimensions, GraphicAssetFormat, GraphicAssetRequest,
    GraphicPageSelection, MaterializedGraphicAsset, RenderEvent, RenderEventEnvelope,
    RenderEventStream,
};

use super::normalize_path;

// Keep these budgets in sync with the browser's included-pdf.ts. A document
// can select the same page repeatedly, so count both input and output pixels.
const MAX_PAGES: usize = 128;
const MAX_SUPPLIED_PIXELS: u64 = 32_000_000;
const MAX_SELECTED_PIXELS: u64 = 48_000_000;

#[derive(Debug, Deserialize)]
pub(super) struct PdfPage {
    asset_ref: String,
    width_px: u32,
    height_px: u32,
    width_pt: f32,
    height_pt: f32,
}

impl PdfPage {
    fn pixels(&self) -> u64 {
        u64::from(self.width_px) * u64::from(self.height_px)
    }

    fn dimensions(&self) -> GraphicAssetDimensions {
        GraphicAssetDimensions {
            width_px: self.width_px,
            height_px: self.height_px,
            density: None,
            natural_width_pt_milli: Some((self.width_pt * 1000.0).round().max(1.0) as u32),
            natural_height_pt_milli: Some((self.height_pt * 1000.0).round().max(1.0) as u32),
        }
    }

    fn hash_png(&self, bytes: Vec<u8>) -> Result<String, String> {
        // Check the actual IHDR dimensions before passing the PNG to the PDF
        // writer. An understated manifest must not bypass the pixel budget.
        if GraphicAssetFormat::from_bytes(&bytes) != Some(GraphicAssetFormat::Png)
            || bytes.get(8..16) != Some(b"\0\0\0\rIHDR")
            || bytes.get(16..20) != Some(&self.width_px.to_be_bytes())
            || bytes.get(20..24) != Some(&self.height_px.to_be_bytes())
        {
            return Err(format!("Invalid included PDF raster: {}", self.asset_ref));
        }
        let request = GraphicAssetRequest::for_embedded_asset(&self.asset_ref);
        MaterializedGraphicAsset::from_source(&request, bytes)
            .map(|asset| asset.content_hash)
            .ok_or_else(|| format!("Invalid included PDF raster: {}", self.asset_ref))
    }
}

fn pdf_path(path: &str) -> Option<String> {
    let path = normalize_path(path).ok()?;
    (!path.contains([':', '\0'])
        && GraphicAssetFormat::from_path(&path) == Some(GraphicAssetFormat::Pdf))
    .then_some(path)
}

fn included_path(envelope: &RenderEventEnvelope) -> Result<Option<String>, String> {
    match &envelope.event {
        RenderEvent::IncludePdf(graphic)
            if matches!(
                envelope.meta.producer,
                EventProducer::Primitive | EventProducer::Macro
            ) =>
        {
            if GraphicAssetFormat::from_path(&graphic.path) != Some(GraphicAssetFormat::Pdf) {
                return Ok(None);
            }
            pdf_path(&graphic.path)
                .map(Some)
                .ok_or_else(|| "Unsafe included PDF path".to_owned())
        }
        _ => Ok(None),
    }
}

fn validate(supplied: &BTreeMap<String, Vec<PdfPage>>) -> Result<(), String> {
    let mut refs = BTreeSet::new();
    let mut pixels = 0;
    for (path, pages) in supplied {
        if pdf_path(path).as_ref() != Some(path) || pages.is_empty() {
            return Err("Missing pages or unsafe included PDF path".to_owned());
        }
        for page in pages {
            let name = &page.asset_ref;
            if !name.starts_with("__latexd_pdf_")
                || !name.ends_with(".png")
                || name.contains([':', '\0', '/', '\\'])
                || !refs.insert(name)
            {
                return Err(format!("Invalid included PDF asset reference: {name}"));
            }
            if !(1..=4096).contains(&page.width_px)
                || !(1..=4096).contains(&page.height_px)
                || page.pixels() > 8_000_000
                || ![page.width_pt, page.height_pt]
                    .iter()
                    .all(|&pt| pt > 0.0 && pt <= 4096.0)
            {
                return Err(format!("Invalid included PDF page dimensions: {name}"));
            }
            pixels += page.pixels();
            if refs.len() > MAX_PAGES || pixels > MAX_SUPPLIED_PIXELS {
                return Err("Included PDFs exceed the raster budget".to_owned());
            }
        }
    }
    Ok(())
}

pub(super) fn prepare(
    stream: &mut RenderEventStream,
    supplied: &BTreeMap<String, Vec<PdfPage>>,
    mut read_asset: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Vec<String>, String> {
    if supplied.is_empty() {
        // Discover only executed inclusions. Leave the original event stream
        // intact for clients that don't provide a rasterization pass.
        let mut paths = BTreeSet::new();
        for envelope in &stream.events {
            if let Some(path) = included_path(envelope)? {
                paths.insert(path);
            }
        }
        return Ok(paths.into_iter().collect());
    }
    validate(supplied)?;
    let mut hashes = BTreeMap::new();
    let mut selected = 0;
    let mut pixels = 0;
    let mut expanded = Vec::with_capacity(stream.events.len());
    for mut envelope in std::mem::take(&mut stream.events) {
        let Some(path) = included_path(&envelope)? else {
            expanded.push(envelope);
            continue;
        };
        let pages = supplied
            .get(&path)
            .ok_or_else(|| format!("Missing raster pages for {path}"))?;
        let RenderEvent::IncludePdf(graphic) = &mut envelope.event else {
            unreachable!();
        };
        let options = graphic.options.take();
        for number in tex_layout::included_pdf_pages(options.as_deref(), pages.len() as u32) {
            let page = &pages[(number - 1) as usize];
            selected += 1;
            pixels += page.pixels();
            if selected > MAX_PAGES || pixels > MAX_SELECTED_PIXELS {
                return Err("Included PDF selection exceeds the raster budget".to_owned());
            }
            let hash = match hashes.entry(&page.asset_ref) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(page.hash_png(read_asset(&page.asset_ref)?)?)
                }
            };
            let mut event = envelope.clone();
            let RenderEvent::IncludePdf(graphic) = &mut event.event else {
                unreachable!();
            };
            graphic.path.clone_from(&page.asset_ref);
            graphic.asset_format = Some(GraphicAssetFormat::Png);
            graphic.asset_hash = Some(hash.clone());
            graphic.asset_dimensions = Some(page.dimensions());
            graphic.page_selection = Some(GraphicPageSelection {
                page: Some(number),
                pagebox: None,
            });
            expanded.push(event);
        }
    }
    for (index, envelope) in expanded.iter_mut().enumerate() {
        envelope.meta.sequence = index as u64 + 1;
    }
    stream.events = expanded;
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use tex_render_model::DrawOp;
    use tex_tokens::ControlSequenceInterner;

    use super::*;

    // A 1x1 opaque RGB image. The point dimensions in the manifest are
    // deliberately different from the raster dimensions.
    const PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2,
        0, 0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156, 99, 96, 96, 96, 0, 0, 0,
        4, 0, 1, 246, 23, 56, 85, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    fn capture(paper: &str, body: &str) -> RenderEventStream {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = tex_vm::Vm::new(&mut interner);
        vm.set_entry_source_path("main.tex");
        vm.enable_render_event_capture();
        vm.enable_structured_table_events();
        let source = format!(
            r"\documentclass[{paper}]{{article}}\usepackage{{pdfpages}}\begin{{document}}{body}\end{{document}}"
        );
        let outcome = vm.run_plain(&source);
        RenderEventStream::new(Some("main.tex".to_owned()), outcome.render_events)
    }

    fn manifest(count: usize) -> BTreeMap<String, Vec<PdfPage>> {
        let pages = (1..=count)
            .map(|number| PdfPage {
                asset_ref: format!("__latexd_pdf_{number}.png"),
                width_px: 1,
                height_px: 1,
                width_pt: 612.0,
                height_pt: 792.0,
            })
            .collect();
        BTreeMap::from([("paper.pdf".to_owned(), pages)])
    }

    #[test]
    fn discovery_only_reports_executed_inclusions_without_changing_events() {
        let mut stream = capture(
            "a4paper",
            r"\iffalse\includepdf{skipped.pdf}\fi\includegraphics{inline.pdf}\includepdf{./paper.pdf}\includepdf[pages=1-last]{paper.pdf}",
        );
        let original = stream.clone();
        let paths = prepare(&mut stream, &BTreeMap::new(), |_| unreachable!()).unwrap();
        assert_eq!(paths, ["paper.pdf"]);
        assert_eq!(stream, original);
        for invalid in [
            "../paper.pdf",
            "/paper.pdf",
            "https://host/paper.pdf",
            r"C:\paper.pdf",
            "paper.png",
        ] {
            assert!(pdf_path(invalid).is_none());
        }
    }

    #[test]
    fn unsafe_executed_pdf_is_a_failed_build_even_without_a_manifest() {
        let mut stream = capture("a4paper", r"\includepdf{paper.pdf}");
        for envelope in &mut stream.events {
            if let RenderEvent::IncludePdf(graphic) = &mut envelope.event {
                graphic.path = "../paper.pdf".into();
            }
        }
        for supplied in [BTreeMap::new(), manifest(1)] {
            assert_eq!(
                prepare(&mut stream.clone(), &supplied, |_| unreachable!()).unwrap_err(),
                "Unsafe included PDF path"
            );
        }
    }

    #[test]
    fn selected_pages_keep_their_source_and_render_in_the_preview_and_pdf() {
        let mut stream = capture("a4paper", r"\includepdf[pages={last,1,2}]{paper.pdf}");
        let source = stream
            .events
            .iter()
            .find(|event| included_path(event).unwrap().is_some())
            .unwrap()
            .meta
            .source
            .clone();
        let mut reads = 0;
        let pending = prepare(&mut stream, &manifest(2), |_| {
            reads += 1;
            Ok(PNG.to_vec())
        })
        .unwrap();
        assert!(pending.is_empty());
        assert_eq!(reads, 2);
        let ir = tex_layout::build_document_ir(&stream, &());
        let pages = tex_layout::build_page_display_lists(
            &ir,
            tex_layout::PageDisplayListOptions::for_document_ir(&ir),
        );
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[0].content_hash, pages[2].content_hash);
        assert_ne!(pages[0].page_id, pages[2].page_id);
        for (page, number) in pages.iter().zip([2, 1, 2]) {
            let [DrawOp::Image(image)] = page.ops.as_slice() else {
                panic!("expected only the selected PDF page");
            };
            assert_eq!(image.asset_ref, format!("__latexd_pdf_{number}.png"));
            assert_eq!(image.asset_format, Some(GraphicAssetFormat::Png));
            assert_eq!(image.page_selection.as_ref().unwrap().page, Some(number));
            assert!(image.asset_hash.is_some());
            assert_eq!(image.source, source);
            assert_eq!(image.natural_width_pt, Some(612.0));
            assert_eq!(image.natural_height_pt, Some(792.0));
            assert!((page.width_pt - 595.276).abs() < 1.0);
            assert!((page.height_pt - 841.89).abs() < 1.0);
            assert!((image.rect.width - page.width_pt).abs() < 0.01);
            assert!((2.0 * image.rect.y + image.rect.height - page.height_pt).abs() < 0.01);
        }
        let pdf = tex_pdf::render_display_list_pdf_with_assets_and_tex_fonts(&pages, |_| {
            Some(PNG.to_vec())
        });
        assert!(String::from_utf8_lossy(&pdf).contains("/Subtype /Image"));
    }

    #[test]
    fn letter_pages_fit_without_scaling_and_body_numbering_resumes() {
        let mut stream = capture(
            "letterpaper",
            r"Before\includepdf[pages=1-last]{paper.pdf}After",
        );
        prepare(&mut stream, &manifest(2), |_| Ok(PNG.to_vec())).unwrap();
        let ir = tex_layout::build_document_ir(&stream, &());
        let pages = tex_layout::build_page_display_lists(
            &ir,
            tex_layout::PageDisplayListOptions::for_document_ir(&ir),
        );
        assert_eq!(pages.len(), 4);
        for page in &pages[1..3] {
            let [DrawOp::Image(image)] = page.ops.as_slice() else {
                panic!("expected only the selected PDF page");
            };
            assert_eq!((image.rect.x, image.rect.y), (0.0, 0.0));
            assert_eq!((image.rect.width, image.rect.height), (612.0, 792.0));
        }
        for index in [0, 3] {
            assert!(pages[index].ops.iter().any(
                |op| matches!(op, DrawOp::TextRun(run) if run.text == (index + 1).to_string())
            ));
        }
    }

    #[test]
    fn rejects_unsafe_or_oversized_manifests_and_mismatched_images() {
        let mut supplied = manifest(1);
        let page = &mut supplied.get_mut("paper.pdf").unwrap()[0];
        let hash = page.hash_png(PNG.to_vec()).unwrap();
        let mut changed = PNG.to_vec();
        // Substitute a valid red pixel's compressed data and CRC.
        changed[44..57].copy_from_slice(&[248, 207, 192, 0, 0, 3, 1, 1, 0, 201, 254, 146, 239]);
        assert_ne!(hash, page.hash_png(changed).unwrap());
        page.width_px = 2;
        assert!(page.hash_png(PNG.to_vec()).is_err());
        page.asset_ref = "__latexd_pdf_/../other.png".to_owned();
        assert!(validate(&supplied).is_err());
        assert!(validate(&manifest(129)).is_err());
        let mut supplied = manifest(5);
        for page in supplied.get_mut("paper.pdf").unwrap() {
            page.width_px = 4000;
            page.height_px = 2000;
        }
        assert!(validate(&supplied).is_err());
        let mut stream = capture(
            "a4paper",
            &format!(r"\includepdf[pages={{{}1}}]{{paper.pdf}}", "1,".repeat(128)),
        );
        let error = prepare(&mut stream, &manifest(1), |_| Ok(PNG.to_vec())).unwrap_err();
        assert!(error.contains("selection exceeds"), "{error}");
    }
}
