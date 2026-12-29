use tex_render_model::{EventProducer, RenderEvent};
use tex_tokens::ControlSequenceInterner;
use tex_vm::Vm;

fn capture_with_files(source: &str, files: &[(&str, &str)]) -> tex_vm::VmOutcome {
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::new(&mut interner);
    vm.set_entry_source_path("main.tex");
    for (path, content) in files {
        vm.mount_file(*path, *content);
    }
    vm.enable_render_event_capture();
    vm.run_plain(source)
}

/// Text, math as `$source$` and `$$source$$`, and list and footnote marks, in
/// document order.
fn flow(outcome: &tex_vm::VmOutcome) -> String {
    let mut flow = String::new();
    for event in &outcome.render_events {
        match &event.event {
            RenderEvent::Text(text) => flow.push_str(&text.text),
            RenderEvent::Space(_) if !flow.ends_with(' ') => flow.push(' '),
            RenderEvent::ParagraphBreak(_) => flow.push_str("/ "),
            RenderEvent::InlineMath(math) => flow.push_str(&format!("${}$", math.raw_source)),
            RenderEvent::DisplayMath(math) => flow.push_str(&format!("$${}$$", math.raw_source)),
            RenderEvent::ListItem(_) => flow.push('*'),
            RenderEvent::BeginFootnote(_) => flow.push('<'),
            RenderEvent::EndFootnote(_) => flow.push('>'),
            _ => {}
        }
    }
    flow.trim().to_string()
}

fn body(preamble: &str, body: &str) -> String {
    let outcome = capture_with_files(
        &format!("{preamble}\\begin{{document}}{body}\\end{{document}}"),
        &[],
    );
    assert_eq!(outcome.diagnostics, [], "{body}");
    flow(&outcome)
}

// TeX drops the space after a control word such as `\ee`.
const EQUATION: &str = r"\newcommand{\be}{\begin{equation}}\newcommand{\ee}{\end{equation}}";
const ARRAY: &str = r"\def\bea{\begin{eqnarray}}\def\eea{\end{eqnarray}}";

#[test]
fn macro_math_stands_at_its_invocation() {
    assert_eq!(
        body(r"\def\emitmath{$x_2$}", r"First \emitmath{} second."),
        "First $x_{2}$ second."
    );
    assert_eq!(
        body(
            r"\newcommand{\eps}{\ensuremath{e}}",
            r"With \eps{} and \eps, twice."
        ),
        "With $e$ and $e$, twice."
    );
}

#[test]
fn text_and_math_of_one_expansion_keep_their_order() {
    assert_eq!(
        body(r"\def\mix{see $x$ and $y$ here}", r"First \mix{} second."),
        "First see $x$ and $y$ here second."
    );
    assert_eq!(
        body(r"\def\mix#1{see $x_#1$ and #1}", r"First \mix{k} second."),
        "First see $x_{k}$ and k second."
    );
}

#[test]
fn ties_in_an_expansion_are_spaces() {
    assert_eq!(body(r"\def\cut{$p$~cut}", r"The \cut{} b"), "The $p$ cut b");
    assert_eq!(
        body(
            r"\def\mix#1{see Eq.~#1 ~with $x$}",
            r"First \mix{2~a} second."
        ),
        "First see Eq. 2 a with $x$ second."
    );
}

#[test]
fn environment_macros_place_the_formula_and_hide_its_source() {
    assert_eq!(
        body(EQUATION, r"First \be a=b \ee second \be c=d\ee third."),
        "First $$a=b$$second $$c=d$$third."
    );
    assert_eq!(
        body(r"\let\beq=\[\let\eeq=\]", r"First \beq a=b\eeq{} second."),
        "First $$a=b$$ second."
    );
}

#[test]
fn environment_macro_rows_drop_labels_with_their_keys() {
    let source = format!(
        r"{ARRAY}\begin{{document}}First \bea a &=& b \label{{p}}\\ c &=& d \label{{q}}\eea second.\end{{document}}"
    );
    let outcome = capture_with_files(&source, &[]);
    assert_eq!(outcome.diagnostics, []);
    let formulas = outcome
        .render_events
        .iter()
        .filter_map(|event| match &event.event {
            RenderEvent::DisplayMath(math) => Some(math.raw_source.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(formulas, [r"a &=& b \\c &=& d"]);
    let labels = outcome
        .render_events
        .iter()
        .filter_map(|event| match &event.event {
            RenderEvent::LabelDefinition(label) => Some(label.key.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(labels, ["p", "q"]);
    assert_eq!(flow(&outcome), r"First $$a &=& b \\c &=& d$$second.");
}

#[test]
fn macro_math_keeps_its_place_in_blocks() {
    let preamble = format!(r"\def\m{{$x$}}{EQUATION}");
    assert_eq!(
        body(
            &preamble,
            r"\begin{itemize}\item One \m{} two.\item \be a=b\ee last\end{itemize}"
        ),
        "*One $x$ two.*$$a=b$$last"
    );
    assert_eq!(
        body(
            &preamble,
            r"\begin{abstract}One \m{} two.\end{abstract} After."
        ),
        "One $x$ two.After."
    );
    assert_eq!(
        body(&preamble, r"Text\footnote{One \m{} two.} after \m."),
        "Text<One $x$ two.> after $x$."
    );
}

#[test]
fn macro_math_in_repeated_inputs_stays_in_each_occurrence() {
    let outcome = capture_with_files(
        r"\def\m{$x$}\begin{document}A \input{child}B \input{child}C\end{document}",
        &[("child.tex", "one \\m{} two ")],
    );
    assert_eq!(outcome.diagnostics, []);
    assert_eq!(flow(&outcome), "A one $x$ two B one $x$ two C");
}

#[test]
fn macro_math_at_the_end_of_an_input_stays_before_the_following_text() {
    for (child, expected) in [
        ("one \\m", "A one $x$ B one $x$ C"),
        ("\\m", "A $x$ B $x$ C"),
        ("\\m\\m", "A $x$$x$ B $x$$x$ C"),
    ] {
        let outcome = capture_with_files(
            r"\def\m{$x$}\begin{document}A \input{child}B \input{child}C\end{document}",
            &[("child.tex", child)],
        );
        assert_eq!(outcome.diagnostics, []);
        assert_eq!(flow(&outcome), expected);
    }
}

#[test]
fn table_math_is_not_repeated_after_the_document() {
    let source = r"\def\m{$y$}\begin{document}First \begin{tabular}{ll}$x$ & \m\end{tabular} second.\end{document}";
    let outcome = capture_with_files(source, &[]);
    assert_eq!(outcome.diagnostics, []);
    assert!(
        !outcome
            .render_events
            .iter()
            .any(|event| matches!(event.event, RenderEvent::InlineMath(_)))
    );
}

#[test]
fn scanner_math_inside_a_macro_argument_is_not_duplicated() {
    let source =
        r"\newcommand{\note}[1]{(#1)}\begin{document}First \note{a $x$ b} second.\end{document}";
    let outcome = capture_with_files(source, &[]);
    assert_eq!(outcome.diagnostics, []);
    let math = outcome
        .render_events
        .iter()
        .filter(|event| matches!(event.event, RenderEvent::InlineMath(_)))
        .map(|event| event.meta.producer)
        .collect::<Vec<_>>();
    assert_eq!(math, [EventProducer::Macro]);
    assert_eq!(flow(&outcome), "First (a $x$ b) second.");
}
