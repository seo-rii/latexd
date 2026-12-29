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

/// Text, math as `$source$` and `$$source$$`, links as `[text]`, fallbacks as
/// `|text|`, and list and footnote marks, in document order.
fn flow(outcome: &tex_vm::VmOutcome) -> String {
    let mut flow = String::new();
    for event in &outcome.render_events {
        match &event.event {
            RenderEvent::Text(text) => flow.push_str(&text.text),
            RenderEvent::Space(_) if !flow.ends_with(' ') => flow.push(' '),
            RenderEvent::ParagraphBreak(_) => flow.push_str("/ "),
            RenderEvent::InlineMath(math) => flow.push_str(&format!("${}$", math.raw_source)),
            RenderEvent::DisplayMath(math) => flow.push_str(&format!("$${}$$", math.raw_source)),
            RenderEvent::InlineCitation(_) => flow.push('@'),
            RenderEvent::InlineLink(link) => flow.push_str(&format!("[{}]", link.text)),
            RenderEvent::ListItem(_) => flow.push('*'),
            RenderEvent::BeginFootnote(_) => flow.push('<'),
            RenderEvent::EndFootnote(_) => flow.push('>'),
            RenderEvent::RawFallback(fallback) => flow.push_str(&format!(
                "|{}|",
                fallback.normalized_visible_text.as_deref().unwrap_or("")
            )),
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

/// Runs the body on its own, as a project build does. The scanner then does not
/// know the macros of the preamble and reads their arguments where they stand.
fn separate_body(preamble: &str, body: &str) -> String {
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::new(&mut interner);
    vm.set_entry_source_path("main.tex");
    vm.enable_render_event_capture();
    vm.run_plain(preamble);
    let outcome = vm.run_plain(&format!("\\begin{{document}}{body}\\end{{document}}"));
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

#[test]
fn math_and_citations_of_one_macro_argument_keep_their_places() {
    const REVISED: &str =
        r"\newcommand{\rev}[1]{#1}\newcommand{\note}[1]{\textbf{#1}}\def\eps{$e$}";
    for (source, expected) in [
        (
            r"\rev{see \cite{k}, where $x_1$ is \(y\) and \ensuremath{z}.}",
            r"see @, where $x_1$ is $y$ and $z$.",
        ),
        (
            r"\rev{a \begin{equation}b\label{b}\end{equation} c \cite{k}: \[d\] e}",
            r"a $$b$$ c @: $$d$$ e",
        ),
        (
            r"\rev{a \be b=c \ee d \cite{k}, \eps{} f}",
            r"a $$b=c$$ d @, $e$ f",
        ),
        (
            r"\rev{a \note{$x$ b \rev{$y$}}, see \cite{k} c}",
            r"a $x$ b $y$, see @ c",
        ),
        (r"\rev{$x$ \cite{k}}", r"$x$@"),
        (r"\rev{\cite{k} $x$}", r"@$x$"),
    ] {
        assert_eq!(
            separate_body(
                &format!("{REVISED}{EQUATION}"),
                &format!("First {source} Last")
            ),
            format!("First {expected} Last"),
            "{source}"
        );
    }
}

#[test]
fn macros_that_repeat_or_add_math_next_to_a_citation_keep_it_once() {
    const MACROS: &str = r"\newcommand{\twice}[1]{#1 #1}\newcommand{\hide}[1]{}\newcommand{\more}[1]{$m$ #1}\newcommand{\rev}[1]{#1}";
    assert_eq!(
        separate_body(MACROS, r"First \twice{a $x$ \cite{k}} Last"),
        "First a $x$@@ Last"
    );
    assert_eq!(
        separate_body(MACROS, r"First \rev{\hide{$z$} $x$ \cite{k}} Last"),
        "First $x$@ Last"
    );
    let added = separate_body(MACROS, r"First \more{b $x$ \cite{k}} Last");
    assert_eq!(added.matches("$m$").count(), 1, "{added}");
    assert_eq!(added.replace("$m$", ""), "First b $x$@ Last");
}

#[test]
fn display_math_of_an_expanded_call_with_a_citation_is_kept() {
    // The scanner expands this call and shows its inline math as text.
    assert_eq!(
        body(
            r"\newcommand{\rev}[1]{#1}",
            r"First \rev{a $x$ \[b\] d \cite{k}} Last"
        ),
        "First a x b d @$$b$$ Last"
    );
}

#[test]
fn math_of_macro_arguments_keeps_the_commands_of_the_source() {
    let macros = r"\newcommand{\rev}[1]{#1}\def\alpha{alpha}";
    for argument in [r"a $\alpha_1$ b", r"a $\alpha_1$ b \cite{k}"] {
        let shown = separate_body(macros, &format!(r"First \rev{{{argument}}} Last"));
        assert!(shown.starts_with(r"First a $\alpha_1$ b"), "{shown}");
    }
}

#[test]
fn math_of_a_macro_table_is_not_repeated_before_the_table() {
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::new(&mut interner);
    vm.set_entry_source_path("main.tex");
    vm.enable_render_event_capture();
    vm.enable_structured_table_events();
    vm.run_plain(
        r"\newcommand{\rev}[1]{#1}\newcommand{\res}{See $a$: \begin{tabular}{l}cell $q$\end{tabular} and $b$}",
    );
    let outcome = vm.run_plain(
        r"\begin{document}First \res{} then \rev{$c$, \begin{tabular}{l}$d$\end{tabular}} last\end{document}",
    );
    assert_eq!(outcome.diagnostics, []);
    let shown = outcome
        .render_events
        .iter()
        .filter_map(|event| match &event.event {
            RenderEvent::InlineMath(math) => Some(format!("${}$", math.raw_source)),
            RenderEvent::Table(table) => Some(table.rows[0].cells[0].text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    for formula in ["$a$", "$b$", "$c$", "cell q", "d"] {
        assert!(shown.iter().any(|shown| shown == formula), "{shown:?}");
    }
    for repeated in ["$q$", "$d$"] {
        assert!(!shown.iter().any(|shown| shown == repeated), "{shown:?}");
    }
}

#[test]
fn paragraphs_of_a_macro_argument_with_math_stay_apart() {
    // The mini kernel of a project prints a paragraph break as a space.
    const MACROS: &str = r"\newcommand{\rev}[1]{#1}\def\par{ }";
    for (source, expected) in [
        ("\\rev{one $x$\n\ntwo}", "one $x$/ two"),
        ("\\rev{one\n\ntwo $x$ end}", "one/ two $x$ end"),
        ("\\rev{\\rev{$x$ one}\n\n$y$ two}", "$x$ one/ $y$ two"),
    ] {
        assert_eq!(
            separate_body(MACROS, &format!("First {source} Last")),
            format!("First {expected} Last"),
            "{source}"
        );
    }
}

#[test]
fn math_next_to_a_link_of_the_same_macro_is_kept() {
    const MACROS: &str = r"\def\data{\href{u}{Data $a$} $v_2$}\newcommand{\rev}[1]{#1}\def\&{and}";
    let flow = separate_body(MACROS, r"First \data{} b Last");
    assert_eq!(flow, "First [Data $a$] $v_{2}$ b Last");
    let flow = separate_body(MACROS, r"First \rev{\href{u}{Data} $x$ b} Last");
    assert_eq!(flow, "First [Data]$x$ b Last");
    // The scanner and the execution read this link differently.
    let flow = separate_body(MACROS, r"First \rev{\href{u}{R\&D} $x$ b} Last");
    assert_eq!(flow.matches("$x$").count(), 1, "{flow}");
}

#[test]
fn math_that_a_link_or_a_fallback_of_an_argument_shows_is_not_repeated() {
    // The mini kernel of a project defines `\href` as a macro.
    const MACROS: &str = r"\newcommand{\rev}[1]{#1}\def\href#1#2{#2}";
    let flow = separate_body(MACROS, r"First \rev{\href{u}{R $a$} $x$ b} Last");
    assert_eq!(flow, "First [R a]$x$ b Last");
    let flow = separate_body(
        MACROS,
        r"First \rev{\begin{unknown}c $a$\end{unknown} $x$ b} Last",
    );
    assert_eq!(flow, "First |c a|$x$ b Last");
}

#[test]
fn all_math_of_a_nested_macro_next_to_a_citation_is_kept() {
    const MACROS: &str = r"\newcommand{\rev}[1]{#1}\def\pair{$a$ and $b$}";
    let flow = separate_body(MACROS, r"First \rev{see \pair{} in \cite{k}} Last");
    assert_eq!(
        [flow.matches("$a$").count(), flow.matches("$b$").count()],
        [1, 1],
        "{flow}"
    );
}
