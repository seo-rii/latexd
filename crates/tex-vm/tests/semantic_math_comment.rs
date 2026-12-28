use tex_render_model::{ProvenanceSpan, RenderEvent, RenderEventEnvelope, SourceSpanRole};
use tex_tokens::ControlSequenceInterner;
use tex_vm::Vm;

fn capture(source: &str) -> tex_vm::VmOutcome {
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::new(&mut interner);
    vm.set_entry_source_path("main.tex");
    vm.enable_render_event_capture();
    vm.run_plain(source)
}

/// Math as `[raw source]` between the visible text, in document order.
fn visible(events: &[RenderEventEnvelope]) -> String {
    let mut visible = String::new();
    for event in events {
        match &event.event {
            RenderEvent::Text(text) => visible.push_str(&text.text),
            RenderEvent::Space(_) => visible.push(' '),
            RenderEvent::ParagraphBreak(_) => visible.push_str(" / "),
            RenderEvent::InlineMath(math) => {
                visible.push_str(&format!("[{}]", math.raw_source));
            }
            RenderEvent::DisplayMath(math) => {
                visible.push_str(&format!("[[{}]]", math.raw_source));
            }
            _ => {}
        }
    }
    visible
        .split(' ')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn body(source: &str) -> String {
    visible(&capture(&format!(r"\begin{{document}}{source}\end{{document}}")).render_events)
}

#[test]
fn commented_dollar_does_not_end_inline_math() {
    assert_eq!(
        body("Before $a^{x}\n%$b^{y}\nc$, after words one.\n\nNext paragraph."),
        "Before [a^{x}\nc], after words one. / Next paragraph."
    );
}

#[test]
fn comments_are_not_part_of_the_formula_in_any_delimiter() {
    for (open, close, shown) in [
        ("$", "$", "[a\nb]"),
        ("$$", "$$", "[[a\nb]]"),
        (r"\(", r"\)", "[a\nb]"),
        (r"\[", r"\]", "[[a\nb]]"),
        (r"\ensuremath{", "}", "[a\nb]"),
        (r"\begin{equation}", r"\end{equation}", "[[a\nb]]"),
        (r"\begin{align*}", r"\end{align*}", "[[a\nb]]"),
    ] {
        for comment in [
            "% plain comment",
            "% two $balanced$ dollars",
            "% one $ dollar",
            "% two $$ dollars",
            r"% \) and \]",
            "% open { brace",
            "% close } brace",
            r"% \end{equation} and \end{align*}",
            r"% \label{old}",
        ] {
            assert_eq!(
                body(&format!("One {open}a\n{comment}\nb{close} two.\n\nThree.")),
                format!("One {shown} two. / Three."),
                "{open}..{close} with {comment}"
            );
        }
    }
}

#[test]
fn escaped_percent_stays_in_the_formula() {
    assert_eq!(
        body("Gain $5\\%$ and \\(6\\%\\) now. $a \\\\% old $\n b$ end."),
        "Gain [5\\%] and [6\\%] now. [a \\\\ b] end."
    );
}

#[test]
fn percent_sign_of_a_formula_does_not_start_a_comment_in_a_caption() {
    let outcome = capture(
        r"\begin{document}\begin{figure}\caption{With $95\%$ confidence}\end{figure}\end{document}",
    );
    let captions = outcome
        .render_events
        .iter()
        .filter_map(|event| match &event.event {
            RenderEvent::Caption(caption) => Some(caption.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(captions, ["With 95% confidence"]);
}

#[test]
fn comment_after_a_command_keeps_the_command_apart_from_the_next_letter() {
    assert_eq!(
        body("$\\alpha%\n b$ and $\\alpha%\nb$ and $a%\nb$"),
        "[\\alpha b] and [\\alpha b] and [ab]"
    );
}

#[test]
fn comments_with_windows_line_endings_end_at_the_line() {
    assert_eq!(
        body("One $a%$ old\r\n+b$ two.\r\n\r\nThree."),
        "One [a+b] two. / Three."
    );
}

#[test]
fn escaped_backslash_before_a_parenthesis_does_not_close_command_math() {
    assert_eq!(
        body(r"One \(a \\) b\) two \[c \\] d\] three"),
        r"One [a \\) b] two [[c \\] d]] three"
    );
}

#[test]
fn commented_dollar_does_not_end_math_inside_wrapped_text() {
    for (before, after) in [
        (r"\footnote{", "}"),
        (r"\emph{", "}"),
        (r"\begin{itemize}\item ", r"\end{itemize}"),
        (r"\begin{abstract}", r"\end{abstract}"),
        (r"\begin{quote}", r"\end{quote}"),
    ] {
        for (open, close) in [("$", "$"), (r"\(", r"\)")] {
            let shown = body(&format!(
                "{before}Keep {open}a%$ \\)\n+b{close} this.{after} Tail."
            ));
            assert!(shown.contains("Keep [a+b] this."), "{before}: {shown}");
            assert!(shown.contains("Tail."), "{before}: {shown}");
        }
    }
}

#[test]
fn commented_label_in_display_math_is_not_defined() {
    for (open, close) in [
        ("$$", "$$"),
        (r"\[", r"\]"),
        (r"\begin{equation}", r"\end{equation}"),
    ] {
        let outcome = capture(&format!(
            "\\begin{{document}}{open}a\n%\\label{{old}}\n\\label{{new}}{close}\\end{{document}}"
        ));
        let labels = outcome
            .render_events
            .iter()
            .filter_map(|event| match &event.event {
                RenderEvent::LabelDefinition(label) => Some(label.key.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(labels, ["new"], "{open}..{close}");
    }
}

#[test]
fn math_with_a_comment_keeps_spans_of_the_original_source() {
    let source = "\\begin{document}One $a\n% old $x$\nb$ two.\\end{document}";
    let outcome = capture(source);
    let event = outcome
        .render_events
        .iter()
        .find(|event| matches!(event.event, RenderEvent::InlineMath(_)))
        .expect("inline math");
    let text = |span: &ProvenanceSpan| match span {
        ProvenanceSpan::File(span) => &source[span.start_utf8 as usize..span.end_utf8 as usize],
        ProvenanceSpan::Generated(_) => "",
    };
    assert_eq!(text(&event.meta.source.primary), "a\n% old $x$\nb");
    let invocation = event
        .meta
        .source
        .related
        .iter()
        .find(|related| related.role == SourceSpanRole::Invocation)
        .expect("invocation span");
    assert_eq!(text(&invocation.span), "$a\n% old $x$\nb$");
}
