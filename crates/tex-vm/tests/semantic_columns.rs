use tex_layout::{PageDisplayListOptions, build_document_ir, build_page_display_lists};
use tex_render_model::{DrawOp, PageDisplayList, Point, ProvenanceSpan, RenderEventStream};
use tex_tokens::ControlSequenceInterner;
use tex_vm::Vm;

// Fits in the article text block but wraps in one of its two columns.
const SENTENCE: &str = "stone stone stone stone stone stone stone stone stone stone stone stone";

fn render(body: &str) -> Vec<PageDisplayList> {
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::new(&mut interner);
    vm.set_entry_source_path("main.tex");
    vm.enable_render_event_capture();
    let result = vm.run_plain(&format!(
        r"\documentclass[twocolumn]{{article}}\begin{{document}}{body}\end{{document}}"
    ));
    let stream = RenderEventStream::new(Some("columns".into()), result.render_events);
    let document = build_document_ir(&stream, &());
    build_page_display_lists(
        &document,
        PageDisplayListOptions::for_document_ir(&document),
    )
}

fn body_runs(page: &PageDisplayList) -> Vec<(&str, Point)> {
    page.ops
        .iter()
        .filter_map(|op| match op {
            DrawOp::TextRun(run)
                if !run.text.trim().is_empty()
                    && !matches!(&run.source.primary, ProvenanceSpan::Generated(span)
                    if span.stable_id.starts_with("page-number:")) =>
            {
                Some((run.text.as_str(), run.origin))
            }
            _ => None,
        })
        .collect()
}

fn assert_sentence(page: &PageDisplayList, wrapped: bool) {
    let runs = body_runs(page);
    let words = runs.iter().map(|(text, _)| text.trim()).collect::<String>();
    assert_eq!(words.replace(' ', ""), SENTENCE.replace(' ', ""));
    assert_eq!(runs.iter().any(|(_, point)| point.y > runs[0].1.y), wrapped);
}

#[test]
fn column_switches_preserve_prior_pages_and_continue_numbering_and_destinations() {
    let prefix = format!(r"\label{{start}}{}", r"Row\par ".repeat(54));
    let standalone = render(&prefix);
    assert_eq!(standalone.len(), 1);
    let first = body_runs(&standalone[0]);
    assert_eq!(first.len(), 54);
    assert!(
        first
            .iter()
            .any(|(_, point)| point.x < standalone[0].width_pt / 2.0)
    );
    assert!(
        first
            .iter()
            .any(|(_, point)| point.x > standalone[0].width_pt / 2.0)
    );

    let pages = render(&format!(
        r"{prefix}\onecolumn\label{{wide}}{SENTENCE}\twocolumn\label{{narrow}}{SENTENCE}\onecolumn"
    ));
    assert_eq!(
        pages.len(),
        3,
        "a trailing switch must not ship an empty sheet"
    );
    assert_eq!(body_runs(&pages[0]), first);
    assert_sentence(&pages[1], false);
    assert_sentence(&pages[2], true);
    for (index, expected_label) in ["start", "wide", "narrow"].iter().enumerate() {
        let page = &pages[index];
        let destinations = page
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::NamedDestination(dest) => Some(dest.name.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(destinations, [*expected_label]);
        let numbers = page
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => match &run.source.primary {
                    ProvenanceSpan::Generated(span)
                        if span.stable_id.starts_with("page-number:") =>
                    {
                        Some((span.stable_id.clone(), run.text.clone()))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>();
        let number = index + 1;
        assert_eq!(
            numbers,
            [(format!("page-number:{number}"), number.to_string())]
        );
    }
}

#[test]
fn only_executed_column_primitives_change_layout_even_after_redefinition() {
    let aliases =
        r"\let\wide\onecolumn\let\narrow\twocolumn\def\onecolumn{Kept}\def\twocolumn{Here}";
    let pages = render(&format!(
        r"{aliases}\iffalse\wide Wrong\narrow\fi\onecolumn\twocolumn\wide {SENTENCE}\narrow {SENTENCE}"
    ));
    assert_eq!(pages.len(), 3);
    let first = body_runs(&pages[0])
        .iter()
        .map(|(text, _)| text.trim())
        .collect::<String>();
    assert_eq!(first, "KeptHere");
    assert_sentence(&pages[1], false);
    assert_sentence(&pages[2], true);
}

#[test]
fn unsupported_patch_code_in_a_start_hook_does_not_create_a_title_page() {
    let source = r"\documentclass[twocolumn]{article}
\usepackage{xpatch}
\def\target{Original}
\AtBeginDocument{\xpretocmd{\target}{HiddenBefore}{Success}{}\xapptocmd{\target}{HiddenAfter}{Success}{}}
\begin{document}
\twocolumn[Heading]
\let\change\xpatchcmd
\change{\target}{Original}{Replacement}{Success}{Failure}
\target
\end{document}";
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::new(&mut interner);
    vm.set_entry_source_path("main.tex");
    vm.enable_render_event_capture();
    let result = vm.run_plain(source);
    let stream = RenderEventStream::new(Some("patch".into()), result.render_events);
    let document = build_document_ir(&stream, &());
    let pages = build_page_display_lists(
        &document,
        PageDisplayListOptions::for_document_ir(&document),
    );
    assert_eq!(pages.len(), 1);
    let text = body_runs(&pages[0])
        .iter()
        .map(|(text, _)| text.trim())
        .collect::<String>();
    assert_eq!(text.replace(' ', ""), "HeadingFailureOriginal");
}

#[test]
fn consecutive_column_switches_without_content_do_not_ship_pages() {
    let pages = render(&format!(
        r"\onecolumn\twocolumn\onecolumn {SENTENCE}\twocolumn"
    ));
    assert_eq!(pages.len(), 1);
    assert_sentence(&pages[0], false);
}
