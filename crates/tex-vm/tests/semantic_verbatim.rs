use tex_render_model::{EventProducer, ProvenanceSpan, RenderEvent, RenderEventEnvelope};
use tex_tokens::ControlSequenceInterner;
use tex_vm::{Vm, VmDiagnosticKind};

fn capture(source: &str) -> tex_vm::VmOutcome {
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::new(&mut interner);
    vm.set_entry_source_path("main.tex");
    vm.enable_render_event_capture();
    vm.run_plain(source)
}

/// Every text run in brackets, math as `$source$`, in document order.
fn runs(events: &[RenderEventEnvelope]) -> String {
    let mut runs = String::new();
    for event in events {
        match &event.event {
            RenderEvent::Text(text) => runs.push_str(&format!("[{}]", text.text)),
            RenderEvent::Space(_) => runs.push(' '),
            RenderEvent::ParagraphBreak(_) => runs.push_str(" / "),
            RenderEvent::InlineMath(math) | RenderEvent::DisplayMath(math) => {
                runs.push_str(&format!("${}$", math.raw_source));
            }
            RenderEvent::InlineCitation(_) => runs.push('@'),
            RenderEvent::ListItem(_) => runs.push('*'),
            RenderEvent::BeginFootnote(_) => runs.push('<'),
            RenderEvent::EndFootnote(_) => runs.push('>'),
            RenderEvent::Heading(heading) => runs.push_str(&format!("#{}#", heading.text)),
            _ => {}
        }
    }
    runs.trim().to_string()
}

fn body(source: &str) -> String {
    let outcome = capture(&format!(r"\begin{{document}}{source}\end{{document}}"));
    assert_eq!(outcome.diagnostics, [], "{source}");
    runs(&outcome.render_events)
}

fn fallback_texts(events: &[RenderEventEnvelope]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match &event.event {
            RenderEvent::RawFallback(event) => event.normalized_visible_text.as_deref(),
            _ => None,
        })
        .collect()
}

#[test]
fn verb_emits_one_literal_run_and_leaves_the_following_text_alone() {
    assert_eq!(
        body("Set \\verb|$HOME| here.\n\nNext $x$ line."),
        "[Set] [$HOME] [here.] / [Next] $x$ [line.]"
    );
    assert_eq!(body(r"A \verb|x_y $k$| b"), "[A] [x_y $k$] [b]");
}

#[test]
fn verb_accepts_any_delimiter_and_the_starred_form() {
    for (source, expected) in [
        (r"\verb|a|", "a"),
        (r"\verb+\textsc{Pythia}+", r"\textsc{Pythia}"),
        (r"\verb!100% sure!", "100% sure"),
        (r"\verb&I K(I,1)   K(I,2)&", "I K(I,1)   K(I,2)"),
        (r"\verb$\$", r"\"),
        (r"\verb}{}", "{"),
        (r"\verb*|a b|", "a b"),
        (r"\verb |a|", "a"),
        (r#"\verb"~^#&""#, "~^#&"),
        (r"\verb|\end{document}|", r"\end{document}"),
        ("\\verb|a\tb|", "a b"),
        (r"\verb|é → ü|", "é → ü"),
    ] {
        assert_eq!(body(&format!("({source})")), format!("[(][{expected}][)]"));
    }
}

#[test]
fn lstinline_accepts_options_delimiters_and_braces() {
    for (source, expected) in [
        (r"\lstinline|a_b|", "a_b"),
        (r"\lstinline{__getitem__}", "__getitem__"),
        (r"\lstinline{f(){return $x;}}", "f(){return $x;}"),
        (r"\lstinline[language=C]!a%b!", "a%b"),
        (r"\lstinline[morekeywords={[2]a}]{b}", "b"),
    ] {
        assert_eq!(body(&format!("({source})")), format!("[(][{expected}][)]"));
    }
}

#[test]
fn spaces_between_verb_and_other_inline_content_are_kept() {
    for (source, expected) in [
        (r"a \verb|x| $y$ b", "[a] [x] $y$ [b]"),
        (r"a \verb|x|~\(y\) b", "[a] [x] $y$ [b]"),
        (r"a \verb|x| ~\cite{k} b", "[a] [x] @ [b]"),
        (r"a \verb|x| \verb|y| b", "[a] [x] [y] [b]"),
        ("a \\verb|x|\n\\cite{k} b", "[a] [x] @ [b]"),
        (r"a \verb|x| \emph{y} b", "[a] [x] [y] [b]"),
        // No space in the source.
        (r"a \verb|x|$y$\verb|z|\cite{k} b", "[a] [x]$y$[z]@ [b]"),
        ("a \\verb|x|\n\n$y$ b", "[a] [x] / $y$ [b]"),
    ] {
        assert_eq!(body(source), expected, "{source}");
        if !source.contains("\n\n") {
            assert_eq!(body(&format!(r"\emph{{{source}}}")), expected, "{source}");
            assert_eq!(
                body(&format!(r"\begin{{center}}{source}\end{{center}}")),
                expected,
                "{source}"
            );
        }
    }
}

#[test]
fn verb_works_in_lists_and_after_line_breaks() {
    assert_eq!(
        body(r"\begin{itemize}\item \verb|$a| b\item c \verb|%|\end{itemize}"),
        "*[$a] [b]*[c] [%]"
    );
    assert_eq!(body(r"a \\ \verb|{| b"), "[a] [{] [b]");
}

#[test]
fn verb_text_in_a_macro_argument_is_restored_from_its_tokens() {
    assert_eq!(
        body(r"A\footnote{see \verb|a_b  \c d|} b"),
        r"[A]<[see] [a_b  \c d]> [b]"
    );
    assert_eq!(
        body(r"\newcommand{\twice}[1]{#1 #1}\twice{\verb|a_b|} c"),
        "[a_b] [a_b] [c]"
    );
    assert_eq!(body(r"\emph{\lstinline{a_b}} c"), "[a_b] [c]");
}

#[test]
fn verb_keeps_special_characters_in_headings_captions_and_references() {
    let source = r"\begin{document}\section{Use \verb|$a_{b}| now}\begin{figure}\caption{Run \lstinline{f(){x}} or \verb|\cmd  [1]|, $y$.}\end{figure}\begin{thebibliography}{9}\bibitem{k} Tool \verb|$HOME| and $z$.\end{thebibliography}\end{document}";
    let outcome = capture(source);
    assert_eq!(outcome.diagnostics, []);
    let texts = outcome
        .render_events
        .iter()
        .filter_map(|event| match &event.event {
            RenderEvent::Heading(event) => Some(event.text.as_str()),
            RenderEvent::Caption(event) => Some(event.text.as_str()),
            RenderEvent::BibliographyItem(event) => Some(event.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        texts,
        [
            "Use $a_{b} now",
            r"Run f(){x} or \cmd  [1], y.",
            "Tool $HOME and z."
        ]
    );
}

#[test]
fn verb_in_a_table_cell_does_not_split_the_table() {
    let source = r"\begin{document}\begin{tabular}{ll}\verb& a_b & & $x$ \\ \verb|c & \d| & \lstinline{e}\end{tabular} after\end{document}";
    let outcome = capture(source);
    assert_eq!(outcome.diagnostics, []);
    assert_eq!(
        fallback_texts(&outcome.render_events),
        [r" a_b  | x ; c & \d | e"]
    );
    assert!(runs(&outcome.render_events).contains("[after]"));
    assert!(!runs(&outcome.render_events).contains("a_b"));
}

#[test]
fn inline_text_does_not_replace_the_fallback_around_it() {
    for (source, expected) in [
        (
            r"\begin{unknown}use \verb|a_b| here\end{unknown}",
            "use a_b here",
        ),
        (r"\begin{unknown}\ss{} here\end{unknown}", "ß here"),
        (
            r"\begin{tabular}{l}\ss{} here\\x\end{tabular}",
            "ß here ; x",
        ),
    ] {
        let outcome = capture(&format!(
            r"\begin{{document}}Before {source} after\end{{document}}"
        ));
        assert_eq!(outcome.diagnostics, [], "{source}");
        assert_eq!(
            fallback_texts(&outcome.render_events),
            [expected],
            "{source}"
        );
        assert_eq!(
            runs(&outcome.render_events),
            "[Before]  [after]",
            "{source}"
        );
    }
}

#[test]
fn a_nested_table_after_verb_keeps_its_label() {
    let source = r"\begin{document}\begin{table}\begin{tabular}{l}\verb|a_b|&\begin{tabular}{l}x\label{inner}\end{tabular}\end{tabular}\end{table}\end{document}";
    let outcome = capture(source);
    let labels = outcome
        .render_events
        .iter()
        .filter(|event| matches!(&event.event, RenderEvent::LabelDefinition(label) if label.key == "inner"))
        .count();
    assert_eq!(labels, 1);
}

#[test]
fn verb_in_a_formula_is_readable() {
    let source = r"\begin{document}\[\verb|random.x_y|(a) > 1 - \verb|score|\]\end{document}";
    let outcome = capture(source);
    assert_eq!(outcome.diagnostics, []);
    let formulas = outcome
        .render_events
        .iter()
        .filter_map(|event| match &event.event {
            RenderEvent::DisplayMath(math) => math.normalized_text.as_deref(),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(formulas, ["random.x_y(a) > 1 - score"]);
}

#[test]
fn wrapper_macros_read_the_text_after_their_call() {
    let source = r"\newcommand{\code}{\verb}\newcommand{\lst}{\lstinline[language=C]}\begin{document}A \code|$x| b \lst{y_1} c\end{document}";
    let outcome = capture(source);
    assert_eq!(outcome.diagnostics, []);
    assert_eq!(runs(&outcome.render_events), "[A] [$x] [b] [y_1] [c]");
}

#[test]
fn verb_in_a_false_conditional_is_hidden() {
    assert_eq!(body(r"a\iffalse \verb|$x| y\fi{} b"), "[a] [b]");
}

#[test]
fn unterminated_verb_ends_with_the_line_and_is_reported() {
    for command in [r"\verb|", r"\lstinline|", r"\lstinline{"] {
        let outcome = capture(&format!(
            "\\begin{{document}}a {command}b $c\nnext $x$ line\\end{{document}}"
        ));
        assert_eq!(
            runs(&outcome.render_events),
            "[a] [b $c] [next] $x$ [line]",
            "{command}"
        );
        assert_eq!(outcome.diagnostics.len(), 1, "{:?}", outcome.diagnostics);
        assert_eq!(outcome.diagnostics[0].kind, VmDiagnosticKind::ExplicitError);
        assert!(
            outcome.diagnostics[0]
                .detail
                .contains("ended by end of line")
        );
    }
}

#[test]
fn verb_text_points_at_its_source_without_the_delimiters() {
    let source = r"\begin{document}A \verb|$x| b\end{document}";
    let outcome = capture(source);
    let event = outcome
        .render_events
        .iter()
        .find(|event| matches!(&event.event, RenderEvent::Text(text) if text.text == "$x"))
        .expect("verb text");
    assert_eq!(event.meta.producer, EventProducer::Primitive);
    let ProvenanceSpan::File(span) = &event.meta.source.primary else {
        panic!("verb text has a file span");
    };
    assert_eq!(
        &source[span.start_utf8 as usize..span.end_utf8 as usize],
        "$x"
    );
}

#[test]
fn a_package_can_declare_lstinline_itself() {
    let outcome = capture(
        r"\newcommand{\lstinline}[1][]{\code}\newcommand{\code}[1]{#1}\begin{document}\lstinline{a_b}\end{document}",
    );
    assert_eq!(outcome.diagnostics, []);
    assert_eq!(runs(&outcome.render_events), "[a_b]");
}

#[test]
fn a_heading_with_verb_and_an_unknown_command_is_kept() {
    for (heading, expected) in [
        (r"\verb|a_b| \unknowncommand end", "a_b end"),
        (r"The \verb|a_b| \unknowncommand end", "The a_b end"),
        (r"The \unknowncommand end \verb|a_b|", "The end a_b"),
    ] {
        let outcome = capture(&format!(
            r"\begin{{document}}First \section{{{heading}}} Last\end{{document}}"
        ));
        let headings = outcome
            .render_events
            .iter()
            .filter_map(|event| match &event.event {
                RenderEvent::Heading(heading) => Some(heading.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(headings, [expected], "{heading}");
    }
}
