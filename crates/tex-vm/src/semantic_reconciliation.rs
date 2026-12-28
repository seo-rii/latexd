use std::{collections::HashMap, ops::ControlFlow};

use camino::{Utf8Path, Utf8PathBuf};
use tex_render_model::{ProvenanceSpan, SourceProvenance, SourceSpan};

/// Source spans grouped by file for containment and overlap queries.
///
/// Every file keeps its spans sorted by start offset with a tree of maximum end
/// offsets above them, so a query only visits the spans it reports. An item with
/// several spans can be reported more than once.
#[derive(Debug, Default)]
pub(super) struct SourceSpanIndex {
    files: HashMap<Utf8PathBuf, FileSpans>,
}

#[derive(Debug, Default)]
struct FileSpans {
    /// `(start, end, item)` sorted by start.
    spans: Vec<(u32, u32, usize)>,
    /// Implicit binary tree with the leaves in its second half.
    max_end: Vec<u32>,
}

impl SourceSpanIndex {
    pub(super) fn new<'a>(
        spans: impl IntoIterator<Item = (&'a Utf8Path, u32, u32, usize)>,
    ) -> Self {
        let mut files = HashMap::<Utf8PathBuf, FileSpans>::new();
        for (path, start, end, item) in spans {
            if let Some(file) = files.get_mut(path) {
                file.spans.push((start, end, item));
            } else {
                files.insert(
                    path.to_owned(),
                    FileSpans {
                        spans: vec![(start, end, item)],
                        max_end: Vec::new(),
                    },
                );
            }
        }
        for file in files.values_mut() {
            file.spans.sort_unstable();
            let leaves = file.spans.len().next_power_of_two();
            file.max_end = vec![0; leaves * 2];
            for (index, &(_, end, _)) in file.spans.iter().enumerate() {
                file.max_end[leaves + index] = end;
            }
            for node in (1..leaves).rev() {
                file.max_end[node] = file.max_end[node * 2].max(file.max_end[node * 2 + 1]);
            }
        }
        Self { files }
    }

    /// Whether `accept` holds for an item with a span that contains the range.
    pub(super) fn any_containing(
        &self,
        path: &Utf8Path,
        start_utf8: u32,
        end_utf8: u32,
        mut accept: impl FnMut(usize) -> bool,
    ) -> bool {
        self.files.get(path).is_some_and(|file| {
            let count = file
                .spans
                .partition_point(|&(start, _, _)| start <= start_utf8);
            file.visit(1, count, end_utf8, &mut |item| {
                if accept(item) {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            })
            .is_break()
        })
    }

    /// Appends the items with a span that shares at least one byte with the range.
    pub(super) fn collect_overlapping(
        &self,
        path: &Utf8Path,
        start_utf8: u32,
        end_utf8: u32,
        items: &mut Vec<usize>,
    ) {
        let (Some(file), Some(min_end)) = (self.files.get(path), start_utf8.checked_add(1)) else {
            return;
        };
        let count = file
            .spans
            .partition_point(|&(start, _, _)| start < end_utf8);
        let _ = file.visit(1, count, min_end, &mut |item| {
            items.push(item);
            ControlFlow::Continue(())
        });
    }

    /// Appends the items with a span that lies within the range.
    pub(super) fn collect_contained(
        &self,
        path: &Utf8Path,
        start_utf8: u32,
        end_utf8: u32,
        items: &mut Vec<usize>,
    ) {
        let Some(file) = self.files.get(path) else {
            return;
        };
        let first = file
            .spans
            .partition_point(|&(start, _, _)| start < start_utf8);
        items.extend(
            file.spans[first..]
                .iter()
                .take_while(|(start, _, _)| *start <= end_utf8)
                .filter(|(_, end, _)| *end <= end_utf8)
                .map(|&(_, _, item)| item),
        );
    }
}

impl FileSpans {
    /// Visits the first `count` spans that end at or after `min_end`.
    fn visit(
        &self,
        node: usize,
        count: usize,
        min_end: u32,
        visit: &mut impl FnMut(usize) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let leaves = self.max_end.len() / 2;
        // The leaves below a node start at the node's leftmost descendant.
        let height = leaves.ilog2() - node.ilog2();
        let first = (node << height) - leaves;
        if first >= count || self.max_end[node] < min_end {
            return ControlFlow::Continue(());
        }
        if node >= leaves {
            return visit(self.spans[first].2);
        }
        self.visit(node * 2, count, min_end, visit)?;
        self.visit(node * 2 + 1, count, min_end, visit)
    }
}

pub(super) fn source_locations_overlap(left: &SourceProvenance, right: &SourceProvenance) -> bool {
    file_locations(left).any(|left_span| {
        file_locations(right).any(|right_span| {
            left_span.path == right_span.path
                && left_span.start_utf8 < right_span.end_utf8
                && right_span.start_utf8 < left_span.end_utf8
        })
    })
}

pub(super) fn call_invocation_primary_anchor(
    source: &SourceProvenance,
) -> Option<(Utf8PathBuf, u32, u32)> {
    if let Some(ProvenanceSpan::File(span)) =
        source.expansion_stack.last().map(|frame| &frame.call_span)
    {
        return Some((span.path.clone(), span.start_utf8, span.end_utf8));
    }
    if let Some(span) = source.related.iter().find_map(|related| {
        if related.role != tex_render_model::SourceSpanRole::Invocation {
            return None;
        }
        match &related.span {
            ProvenanceSpan::File(span) => Some(span),
            ProvenanceSpan::Generated(_) => None,
        }
    }) {
        return Some((span.path.clone(), span.start_utf8, span.end_utf8));
    }
    match &source.primary {
        ProvenanceSpan::File(span) => Some((span.path.clone(), span.start_utf8, span.end_utf8)),
        ProvenanceSpan::Generated(_) => None,
    }
}

fn file_locations(source: &SourceProvenance) -> impl Iterator<Item = &SourceSpan> {
    std::iter::once(&source.primary)
        .chain(source.related.iter().map(|related| &related.span))
        .chain(
            source
                .expansion_stack
                .iter()
                .flat_map(|frame| std::iter::once(&frame.call_span).chain(&frame.definition_span)),
        )
        .filter_map(|span| match span {
            ProvenanceSpan::File(span) => Some(span),
            ProvenanceSpan::Generated(_) => None,
        })
}

#[cfg(test)]
mod tests {
    use tex_render_model::{
        ExpansionFrame, GeneratedBy, ProvenanceSpan, SourceProvenance, SourceSpan, SourceSpanRole,
    };

    use super::{SourceSpanIndex, call_invocation_primary_anchor, source_locations_overlap};

    #[test]
    fn span_index_reports_the_spans_that_a_linear_scan_reports() {
        let mut seed = 7u32;
        let mut next = |limit: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % limit
        };
        for count in [0, 1, 2, 3, 7, 8, 9, 40] {
            let spans = (0..count)
                .map(|item| {
                    let path = camino::Utf8Path::new(["a.tex", "b.tex"][next(2) as usize]);
                    let start = next(24);
                    (path, start, start + next(12), item)
                })
                .collect::<Vec<_>>();
            let index = SourceSpanIndex::new(spans.iter().copied());
            for path in ["a.tex", "b.tex", "c.tex"].map(camino::Utf8Path::new) {
                for start in 0..30 {
                    for end in start..36 {
                        let expected = |matches: &dyn Fn(u32, u32) -> bool| {
                            spans
                                .iter()
                                .filter(|span| span.0 == path && matches(span.1, span.2))
                                .map(|span| span.3)
                                .collect::<Vec<_>>()
                        };
                        let sorted = |mut items: Vec<usize>| {
                            items.sort_unstable();
                            items
                        };
                        let mut containing = Vec::new();
                        assert!(!index.any_containing(path, start, end, |item| {
                            containing.push(item);
                            false
                        }));
                        assert_eq!(
                            sorted(containing),
                            expected(&|left, right| left <= start && end <= right)
                        );
                        let mut overlapping = Vec::new();
                        index.collect_overlapping(path, start, end, &mut overlapping);
                        assert_eq!(
                            sorted(overlapping),
                            expected(&|left, right| left < end && start < right)
                        );
                        let mut contained = Vec::new();
                        index.collect_contained(path, start, end, &mut contained);
                        assert_eq!(
                            sorted(contained),
                            expected(&|left, right| start <= left && right <= end)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn span_index_does_not_visit_earlier_spans_below_an_enclosing_span() {
        // The first span encloses the file, so a running maximum of the end
        // offsets would keep every lookup scanning back to the start.
        let path = camino::Utf8Path::new("main.tex");
        let index = SourceSpanIndex::new(
            std::iter::once((path, 0, 10_000, 0))
                .chain((0..1_000).map(|item| (path, item * 10, item * 10 + 9, item as usize + 1))),
        );
        for item in 0..1_000 {
            let mut visited = 0;
            index.any_containing(path, item * 10 + 2, item * 10 + 4, |_| {
                visited += 1;
                false
            });
            assert_eq!(visited, 2);
        }
    }

    #[test]
    fn overlap_identity_ignores_origin_metadata() {
        let left = SourceProvenance::file("main.tex", 10, 20)
            .with_generated_by(GeneratedBy::MacroExpansion);
        let mut right =
            SourceProvenance::file("main.tex", 15, 25).with_generated_by(GeneratedBy::Fallback);
        right.expansion_stack_truncated = true;

        assert!(source_locations_overlap(&left, &right));
    }

    #[test]
    fn overlap_identity_includes_related_and_expansion_locations() {
        let left = SourceProvenance::generated("left", "generated left")
            .with_related(SourceSpanRole::Argument, file_span("included.tex", 30, 40));
        let right = SourceProvenance::generated("right", "generated right").with_expansion_frame(
            ExpansionFrame {
                call_span: file_span("call.tex", 5, 10),
                definition_span: Some(file_span("included.tex", 35, 45)),
                command_name: Some("wrapper".to_string()),
            },
        );

        assert!(source_locations_overlap(&left, &right));
    }

    #[test]
    fn overlap_identity_rejects_touching_or_cross_file_locations() {
        let source = SourceProvenance::file("main.tex", 10, 20);
        let touching = SourceProvenance::file("main.tex", 20, 30);
        let other_file = SourceProvenance::file("chapter.tex", 15, 25);

        assert!(!source_locations_overlap(&source, &touching));
        assert!(!source_locations_overlap(&source, &other_file));
    }

    #[test]
    fn insertion_anchor_prefers_the_terminal_expansion_call() {
        let source = SourceProvenance::file("main.tex", 70, 80)
            .with_related(SourceSpanRole::Invocation, file_span("main.tex", 50, 60))
            .with_expansion_frame(expansion_frame(file_span("main.tex", 20, 30)))
            .with_expansion_frame(expansion_frame(file_span("main.tex", 10, 20)));

        assert_eq!(
            call_invocation_primary_anchor(&source),
            Some(("main.tex".into(), 10, 20))
        );
    }

    #[test]
    fn insertion_anchor_does_not_search_past_a_generated_terminal_call() {
        let source = SourceProvenance::file("main.tex", 70, 80)
            .with_related(SourceSpanRole::Invocation, file_span("main.tex", 50, 60))
            .with_expansion_frame(expansion_frame(file_span("main.tex", 10, 20)))
            .with_expansion_frame(expansion_frame(ProvenanceSpan::Generated(
                tex_render_model::GeneratedSpan {
                    stable_id: "terminal".to_string(),
                    description: "generated terminal frame".to_string(),
                },
            )));

        assert_eq!(
            call_invocation_primary_anchor(&source),
            Some(("main.tex".into(), 50, 60))
        );
    }

    #[test]
    fn insertion_anchor_falls_back_from_invocation_to_primary() {
        let invocation = SourceProvenance::file("main.tex", 70, 80)
            .with_related(SourceSpanRole::Invocation, file_span("main.tex", 50, 60));
        let primary = SourceProvenance::file("main.tex", 70, 80);
        let generated = SourceProvenance::generated("generated", "no file anchor");

        assert_eq!(
            call_invocation_primary_anchor(&invocation),
            Some(("main.tex".into(), 50, 60))
        );
        assert_eq!(
            call_invocation_primary_anchor(&primary),
            Some(("main.tex".into(), 70, 80))
        );
        assert_eq!(call_invocation_primary_anchor(&generated), None);
    }

    fn file_span(path: &str, start_utf8: u32, end_utf8: u32) -> ProvenanceSpan {
        ProvenanceSpan::File(SourceSpan {
            path: path.into(),
            start_utf8,
            end_utf8,
        })
    }

    fn expansion_frame(call_span: ProvenanceSpan) -> ExpansionFrame {
        ExpansionFrame {
            call_span,
            definition_span: None,
            command_name: Some("wrapper".to_string()),
        }
    }
}
