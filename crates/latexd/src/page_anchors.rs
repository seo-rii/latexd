//! Navigation hints for the native viewer, independent of page paint and order.

use std::collections::{BTreeMap, BTreeSet};

use camino::{Utf8Path, Utf8PathBuf};
use hmr_protocol::PageAnchors;
use tex_render_model::{DrawOp, PageDisplayList, ProvenanceSpan};

mod synctex;
pub(super) use synctex::collect_external;
#[cfg(test)]
use synctex::from_synctex;

const MAX_PER_KIND: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Label,
    Source,
}

#[derive(Default)]
struct Owners(BTreeMap<(Kind, [u8; 32]), Option<usize>>);

impl Owners {
    // Resolve uniqueness across the whole document *before* sampling. Otherwise
    // a repeated header dropped by one page's cap could identify another page.
    fn record(&mut self, kind: Kind, hash: blake3::Hash, page: usize) {
        let key = (kind, *hash.as_bytes());
        let owner = self.0.entry(key).or_insert(Some(page));
        if *owner != Some(page) {
            *owner = None;
        }
    }

    // The lowest hashes give a deterministic sample even after reordering.
    fn finish(self, page_id: impl Fn(usize) -> String) -> BTreeMap<String, PageAnchors> {
        let mut result = BTreeMap::<String, PageAnchors>::new();
        for ((kind, key), owner) in self.0 {
            let Some(index) = owner else { continue };
            let anchors = result.entry(page_id(index)).or_default();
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
}

fn source_key(path: &Utf8Path, line: &str) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(path.as_str().as_bytes());
    hasher.update(&[0]);
    hasher.update(line.as_bytes());
    hasher.finalize()
}

pub(super) fn collect(
    pages: &[PageDisplayList],
    files: &BTreeMap<Utf8PathBuf, String>,
) -> BTreeMap<String, PageAnchors> {
    let mut owners = Owners::default();
    let mut positions = BTreeMap::<&Utf8PathBuf, BTreeSet<(usize, usize)>>::new();
    for (index, page) in pages.iter().enumerate() {
        for op in &page.ops {
            let source = match op {
                DrawOp::NamedDestination(dest) => {
                    if !dest.name.is_empty() {
                        owners.record(Kind::Label, blake3::hash(dest.name.as_bytes()), index);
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

    record_sources(&mut owners, positions, files);
    owners.finish(|index| pages[index].page_id.clone())
}

/// What a page of the TeX-compatible engine shows.
pub(super) struct EnginePage {
    pub page_id: String,
    pub destinations: Vec<Vec<u8>>,
    /// File and byte offset of each run of characters.
    pub sources: Vec<(Utf8PathBuf, usize)>,
}

pub(super) fn collect_engine(
    pages: &[EnginePage],
    files: &BTreeMap<Utf8PathBuf, String>,
) -> BTreeMap<String, PageAnchors> {
    let mut owners = Owners::default();
    let mut positions = BTreeMap::<&Utf8PathBuf, BTreeSet<(usize, usize)>>::new();
    for (index, page) in pages.iter().enumerate() {
        for name in &page.destinations {
            owners.record(Kind::Label, blake3::hash(name), index);
        }
        for (path, offset) in &page.sources {
            if files.contains_key(path) {
                positions.entry(path).or_default().insert((*offset, index));
            }
        }
    }
    record_sources(&mut owners, positions, files);
    owners.finish(|index| pages[index].page_id.clone())
}

fn record_sources(
    owners: &mut Owners,
    positions: BTreeMap<&Utf8PathBuf, BTreeSet<(usize, usize)>>,
    files: &BTreeMap<Utf8PathBuf, String>,
) {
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
                let hash = key.get_or_insert_with(|| source_key(path, line));
                owners.record(Kind::Source, *hash, index);
            }
            if offsets.peek().is_none() {
                break;
            }
        }
    }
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

    #[test]
    fn external_pages_follow_captured_lines_not_sheet_numbers_or_working_directories() {
        let files = BTreeMap::from([
            ("main.tex".into(), "Header\nIntro\n".into()),
            ("part a.tex".into(), "내용\n".into()),
        ]);
        let trace = "SyncTeX Version:1\nInput:1:/capture/./main.tex\nContent:\n\
                     {1\n(1,1:1,2:3,4,5\nx1,2:5,6\n}1\n\
                     Input:4:./part a.tex\nInput:5:/outside/main.tex\n\
                     {2\n(1,1:7,8:3,4,5\nx4,1:4,5\nx5,2:4,5\n}2\nPostamble:\n";
        let anchors =
            from_synctex(trace, "/capture".as_ref(), &files, &["first", "target"]).unwrap();
        assert_eq!(anchors["first"].sources.len(), 1);
        assert_eq!(anchors["target"].sources.len(), 1);
        assert_ne!(anchors["first"], anchors["target"]);
        let shifted = from_synctex(
            "SyncTeX Version:1\nInput:7:/other/part a.tex\nContent:\n{1\nx7,2:9,9\n}1\nPostamble:\n",
            "/other".as_ref(),
            &BTreeMap::from([("part a.tex".into(), "new\r\n내용\r\n".into())]),
            &["moved"],
        ).unwrap();
        assert_eq!(anchors["target"], shifted["moved"]);
    }

    #[test]
    fn external_anchors_need_complete_matching_sheets_and_local_sources() {
        let files = BTreeMap::from([("main.tex".into(), "Body\n".into())]);
        let trace = "SyncTeX Version:1\nInput:1:main.tex\nContent:\n{1\nx1,1:1,2\n}1\nPostamble:\n";
        let parse = |input: &str| from_synctex(input, "/root".as_ref(), &files, &["only"]);
        assert!(parse(trace).unwrap().contains_key("only"));
        for invalid in [
            trace.replace("}1", "}2"),
            trace.replace("Postamble:", ""),
            trace.replace("{1", "{2"),
            trace.replace("{1", "{1\n{1"),
            trace.replace("Input:1:", "Input:1:other.tex\nInput:1:"),
        ] {
            assert!(parse(&invalid).is_none(), "{invalid}");
        }
        assert!(from_synctex(trace, "/root".as_ref(), &files, &["a", "b"]).is_none());
        for ignored in [
            trace.replace("main.tex", "../main.tex"),
            trace.replace("main.tex", "/some/root/main.tex"),
            trace.replace("x1,1", "x1,20"),
            trace.replace("x1,1", "x7,1"),
        ] {
            assert!(parse(&ignored).unwrap().is_empty());
        }
    }
}
