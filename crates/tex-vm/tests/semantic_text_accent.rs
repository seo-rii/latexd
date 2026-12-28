use tex_render_model::{ProvenanceSpan, RenderEvent, RenderEventEnvelope};
use tex_tokens::ControlSequenceInterner;
use tex_vm::Vm;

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
            RenderEvent::InlineMath(math) => runs.push_str(&format!("${}$", math.raw_source)),
            RenderEvent::ListItem(_) => runs.push('*'),
            RenderEvent::BeginFootnote(_) => runs.push('<'),
            RenderEvent::EndFootnote(_) => runs.push('>'),
            RenderEvent::Heading(heading) => runs.push_str(&format!("#{}#", heading.text)),
            RenderEvent::Caption(caption) => runs.push_str(&format!("({})", caption.text)),
            RenderEvent::BibliographyItem(item) => runs.push_str(&format!("({})", item.text)),
            RenderEvent::RawFallback(fallback) => runs.push_str(&format!(
                "|{}|",
                fallback.normalized_visible_text.as_deref().unwrap_or("")
            )),
            _ => {}
        }
    }
    runs.trim().to_string()
}

/// The runs of a body, which must not depend on a document class.
fn body(source: &str) -> String {
    let [plain, article] = ["", r"\documentclass{article}"].map(|class| {
        let outcome = capture(&format!(
            r"{class}\begin{{document}}{source}\end{{document}}"
        ));
        assert_eq!(outcome.diagnostics, [], "{source}");
        runs(&outcome.render_events)
    });
    assert_eq!(plain, article, "{source}");
    plain
}

#[test]
fn accents_belong_to_the_word_around_them() {
    assert_eq!(
        body(r#"Caf\'e na\"{\i}ve gar\c con \v S\'{\i}ma, Erd\H{o}s."#),
        "[Café] [naïve] [garçon] [Šíma,] [Erdős.]"
    );
    assert_eq!(
        body(r"\`a \^{o} \~n \=e \.z \u{g} \r{u} \k a \a'e"),
        "[à] [ô] [ñ] [ē] [ż] [ğ] [ů] [ą] [é]"
    );
    assert_eq!(body(r"Nguy\~{\^e}n"), "[Nguyê\u{303}n]");
}

#[test]
fn accents_work_in_blocks_and_styles() {
    assert_eq!(body(r"\begin{itemize}\item Caf\'e\end{itemize}"), "*[Café]");
    assert_eq!(body(r"A\footnote{Caf\'e \v{s}} b"), "[A]<[Café] [š]> [b]");
    assert_eq!(body(r"\emph{Caf\'e} \textbf{\v{S}}"), "[Café] [Š]");
    assert_eq!(body(r"\emph{\textit{Caf\'e} \textbf{\v{S}}}"), "[Café] [Š]");
    assert_eq!(
        body(r#"\section{Schr\"odinger \c{c}a}"#),
        "#Schrödinger ça#"
    );
    assert_eq!(
        body(r"\begin{figure}\caption{Erd\H{o}s and Stra{\ss}e}\end{figure}"),
        "(Erdős and Straße)"
    );
    assert_eq!(
        body(
            r"\begin{thebibliography}{9}\bibitem{a} P. Erd\H{o}s, {\v C}ech, M{\o}ller\end{thebibliography}"
        ),
        "(P. Erdős, Čech, Møller)"
    );
    assert_eq!(
        body(r"\begin{tabular}{ll}Caf\'e & \c{c}a\\ \v{s} & x\end{tabular}"),
        "|Café | ça ; š | x|"
    );
}

#[test]
fn accents_work_in_macros_and_their_arguments() {
    assert_eq!(
        body(r#"\newcommand{\goedel}{G\"odel}By \goedel{} now"#),
        "[By] [Gödel] [now]"
    );
    assert_eq!(
        body(r"\newcommand{\name}[1]{(#1)}By \name{Caf\'e} now"),
        "[By] [(Café)] [now]"
    );
    assert_eq!(
        body(r"\newcommand{\twice}[1]{\'{#1}\`{#1}}\twice{e}"),
        "[éè]"
    );
}

#[test]
fn an_accent_without_a_letter_is_a_character() {
    assert_eq!(body(r"/\~{}home"), "[/~home]");
    assert_eq!(
        body(
            r"\begin{thebibliography}{9}\bibitem{a} See /\~{}home\end{thebibliography}\section{A \~{}b}"
        ),
        "(See /~home)#A ~b#"
    );
}

#[test]
fn unsupported_accent_arguments_keep_their_text() {
    let source = r"\def\e{e}\begin{document}Caf\'\e s\end{document}";
    let outcome = capture(source);
    assert_eq!(outcome.diagnostics, []);
    assert!(outcome.output.contains("Cafes"), "{}", outcome.output);
}

#[test]
fn accents_in_formulas_stay_in_their_source() {
    assert_eq!(body(r"$x\mbox{\'e}$ \'e"), r"$x\mbox{\'e}$ [é]");
}

#[test]
fn formulas_without_a_readable_form_do_not_turn_into_accents() {
    // Many documents redefine `\v` and `\d` for use in formulas.
    let preamble = r"\renewcommand{\v}[1]{\mathbf{#1}}\renewcommand{\d}{\partial}";
    for formula in [r"$\v{x}$", r"\(\v{x}\)", r"$\d x$"] {
        for (open, close, shown) in [
            (r"\section{", "}", "#At x é#"),
            (r"\begin{figure}\caption{", r"}\end{figure}", "(At x é)"),
            (r"\begin{unknown}", r"\end{unknown}", "|At x é|"),
        ] {
            let outcome = capture(&format!(
                r"{preamble}\begin{{document}}{open}At {formula} \'e{close}\end{{document}}"
            ));
            assert_eq!(
                runs(&outcome.render_events),
                shown,
                "{open}{formula}{close}"
            );
        }
    }
}

#[test]
fn letter_commands_do_not_join_table_cells() {
    // TeX drops the space after a command such as `\AA`, but the space here
    // belongs to the separator between two cells.
    assert_eq!(
        body(r"\begin{tabular}{ll}\AA & b\\ \'\i & \ss \\ x\o{} & \v \i \\ c & d\end{tabular}"),
        "|Å | b ; í | ß ; xø | i\u{30c} ; c | d|"
    );
}

#[test]
fn redefined_accent_names_are_not_accents() {
    for definition in [r"\def\d{D}", r"\renewcommand{\d}{D}", r"\let\d\D"] {
        let outcome = capture(&format!(
            r"\def\D{{D}}{definition}\begin{{document}}A \d b C\end{{document}}"
        ));
        assert_eq!(
            runs(&outcome.render_events),
            "[A] [D][b] [C]",
            "{definition}"
        );
    }

    let outcome = capture(
        r"\renewcommand{\d}{}\begin{document}\begin{unknown}A \d quark, Caf\'e\end{unknown}\end{document}",
    );
    assert_eq!(runs(&outcome.render_events), "|A quark, Café|");
}

#[test]
fn names_that_the_preamble_redefines_are_not_accents_in_a_separate_body_run() {
    // Project builds run the body on its own, after the preamble or from a
    // restored checkpoint of it.
    let body =
        r"\begin{document}A \d b \begin{unknown}C \c quark, Caf\'e\end{unknown}\end{document}";
    for definition in [r"\def\d{D}", r"\renewcommand{\d}{D}", r"\let\d\D"] {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.set_entry_source_path("main.tex");
        vm.enable_render_event_capture();
        vm.run_plain(&format!(
            r"\documentclass{{article}}\def\D{{D}}\def\c{{}}{definition}"
        ));
        let checkpoint = vm.snapshot();
        let expected = "[A] [D][b] |C quark, Café|";
        assert_eq!(
            runs(&vm.run_plain(body).render_events),
            expected,
            "{definition}"
        );

        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::try_restore(&mut interner, &checkpoint).expect("restore the preamble");
        vm.set_entry_source_path("main.tex");
        vm.enable_render_event_capture();
        assert_eq!(
            runs(&vm.run_plain(body).render_events),
            expected,
            "{definition} after a restore"
        );
    }
}

#[test]
fn accents_do_not_replace_the_fallback_of_an_unknown_environment() {
    let outcome = capture(
        r#"\begin{document}\begin{unknown}The na\"{\i}ve role, see \ref{a}.\end{unknown}\end{document}"#,
    );
    assert_eq!(runs(&outcome.render_events), "|The naïve role, see [?].|");
}

#[test]
fn tab_commands_are_not_accents() {
    // The VM does not know the tab command `\>`, so diagnostics are expected.
    let outcome =
        capture(r"\begin{document}\begin{tabbing}a\=e \\ \> i\end{tabbing}\end{document}");
    assert_eq!(runs(&outcome.render_events), "|a e i|");
}

#[test]
fn accented_text_points_at_its_source() {
    let source = r"\begin{document}A Caf\'{e}s b\end{document}";
    let outcome = capture(source);
    let word = outcome
        .render_events
        .iter()
        .find(|event| matches!(&event.event, RenderEvent::Text(text) if text.text == "Cafés"))
        .expect("accented word");
    let ProvenanceSpan::File(span) = &word.meta.source.primary else {
        panic!("expected a file span");
    };
    assert_eq!(
        &source[span.start_utf8 as usize..span.end_utf8 as usize],
        r"Caf\'{e}s"
    );
}
