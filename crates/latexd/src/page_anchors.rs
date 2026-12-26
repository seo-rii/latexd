//! Navigation hints for the native viewer, independent of page paint and order.

use std::collections::{BTreeMap, BTreeSet};

use camino::Utf8PathBuf;
use hmr_protocol::PageAnchors;
use tex_render_model::{DrawOp, PageDisplayList, ProvenanceSpan};

const MAX_PER_KIND: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Label,
    Source,
}

pub(super) fn collect(
    pages: &[PageDisplayList],
    files: &BTreeMap<Utf8PathBuf, String>,
) -> BTreeMap<String, PageAnchors> {
    // Resolve uniqueness across the whole document *before* sampling. Otherwise
    // a repeated header dropped by one page's cap could identify another page.
    let mut owners = BTreeMap::new();
    let mut record = |kind: Kind, hash: blake3::Hash, page: usize| {
        let key = (kind, *hash.as_bytes());
        let owner = owners.entry(key).or_insert(Some(page));
        if *owner != Some(page) {
            *owner = None;
        }
    };

    let mut positions = BTreeMap::<&Utf8PathBuf, BTreeSet<(usize, usize)>>::new();
    for (index, page) in pages.iter().enumerate() {
        for op in &page.ops {
            let source = match op {
                DrawOp::NamedDestination(dest) => {
                    if !dest.name.is_empty() {
                        record(Kind::Label, blake3::hash(dest.name.as_bytes()), index);
                    }
                    continue;
                }
                DrawOp::TextRun(run) => &run.source,
                DrawOp::Image(image) => &image.source,
                _ => continue,
            };
            // Related spans can point to the same macro definition on many pages.
            let ProvenanceSpan::File(span) = &source.primary else {
                continue;
            };
            if span.start_utf8 < span.end_utf8
                && files.get(&span.path).is_some_and(|text| {
                    text.get(span.start_utf8 as usize..span.end_utf8 as usize)
                        .is_some()
                })
            {
                positions
                    .entry(&span.path)
                    .or_default()
                    .insert((span.start_utf8 as usize, index));
            }
        }
    }

    // Walk each referenced file once. Offsets locate original input lines but
    // are deliberately excluded from their keys so preceding edits can shift them.
    for (path, offsets) in positions {
        let text = &files[path];
        let mut offsets = offsets.into_iter().peekable();
        let mut end = 0;
        for line in text.split_inclusive('\n') {
            end += line.len();
            let line = line.trim();
            let mut key = None;
            while let Some((_, index)) = offsets.next_if(|(offset, _)| *offset < end) {
                if line.is_empty() {
                    continue;
                }
                let hash = key.get_or_insert_with(|| {
                    let mut hasher = blake3::Hasher::new();
                    hasher.update(path.as_str().as_bytes());
                    hasher.update(&[0]);
                    hasher.update(line.as_bytes());
                    hasher.finalize()
                });
                record(Kind::Source, *hash, index);
            }
            if offsets.peek().is_none() {
                break;
            }
        }
    }

    // Taking the lowest hashes gives a deterministic sample even after reordering.
    let mut result = BTreeMap::<String, PageAnchors>::new();
    for ((kind, key), owner) in owners {
        let Some(index) = owner else { continue };
        let anchors = result.entry(pages[index].page_id.clone()).or_default();
        let list = match kind {
            Kind::Label => &mut anchors.labels,
            Kind::Source => &mut anchors.sources,
        };
        if list.len() < MAX_PER_KIND {
            list.push(blake3::Hash::from(key).to_hex()[..32].to_owned());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::capture_internal_render_ir;
    use tex_render_model::{Destination, Point, SourceProvenance};

    #[test]
    fn shared_labels_and_source_lines_do_not_identify_either_page() {
        let capture = capture_internal_render_ir(
            "main.tex",
            r"\begin{document}Same visible text.\end{document}",
            &(),
        );
        let mut first = capture.page_display_lists[0].clone();
        first.ops.push(DrawOp::NamedDestination(Destination {
            name: "repeated".into(),
            point: Point { x: 0.0, y: 0.0 },
            source: SourceProvenance::generated("label", "test"),
        }));
        let mut second = first.clone();
        second.page_id = "other".into();
        let unique = collect(std::slice::from_ref(&first), &capture.source_files);
        assert_eq!(unique[&first.page_id].sources.len(), 1);
        assert_eq!(unique[&first.page_id].labels.len(), 1);
        assert!(collect(&[first, second], &capture.source_files).is_empty());
    }

    #[test]
    fn source_keys_follow_utf8_lines_across_edits_and_distinguish_included_files() {
        let capture =
            capture_internal_render_ir("main.tex", r"\begin{document}Text.\end{document}", &());
        let page = |id: &str, file: &str, offset: u32| {
            let mut page = capture.page_display_lists[0].clone();
            page.page_id = id.into();
            for op in &mut page.ops {
                if let DrawOp::TextRun(run) = op {
                    run.source = SourceProvenance::file(file, offset, offset + 4);
                }
            }
            page
        };
        let files = BTreeMap::from([
            ("a.tex".into(), "앞\r\n  Text.\r\n".into()),
            ("b.tex".into(), "Text.".into()),
        ]);
        let pages = [page("first", "a.tex", 7), page("second", "b.tex", 0)];
        let anchors = collect(&pages, &files);
        assert_ne!(anchors["first"].sources, anchors["second"].sources);
        let shifted = collect(
            &[page("moved", "a.tex", 0)],
            &BTreeMap::from([("a.tex".into(), "Text.".into())]),
        );
        assert_eq!(anchors["first"], shifted["moved"]);
        assert!(
            collect(
                &[page("invalid", "a.tex", 1), page("missing", "c.tex", 0)],
                &files
            )
            .is_empty()
        );
    }

    #[test]
    fn sampling_is_bounded_and_independent_of_destination_order() {
        let capture =
            capture_internal_render_ir("main.tex", r"\begin{document}Text.\end{document}", &());
        let mut page = capture.page_display_lists[0].clone();
        page.ops = (0..MAX_PER_KIND * 2)
            .map(|i| {
                DrawOp::NamedDestination(Destination {
                    name: format!("label-{i}"),
                    point: Point { x: 0.0, y: 0.0 },
                    source: SourceProvenance::generated("label", "test"),
                })
            })
            .collect();
        let forward = collect(std::slice::from_ref(&page), &capture.source_files);
        assert_eq!(forward[&page.page_id].labels.len(), MAX_PER_KIND);
        page.ops.reverse();
        assert_eq!(forward, collect(&[page], &capture.source_files));
    }
}
