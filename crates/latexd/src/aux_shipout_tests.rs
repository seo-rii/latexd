use crate::compiler::{CompileRequest, CompilerDriver};
use camino::Utf8PathBuf;
use tex_render_model::{DrawOp, FontSeries, PageDisplayList};

#[tokio::test]
async fn aux_page_numbers_follow_display_math_shipout_and_clean_rebuild() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let build_root = root.join(".latexd/build");
    let mut source =
        String::from(r"\documentclass{article}\begin{document}See page \pageref{tail}.");
    source.push_str(&r"\[\frac{x_1+x_2}{y_1+y_2}=z^2\]".repeat(32));
    source.push_str(r"\section{Tail}\label{tail}Last paragraph.\end{document}");
    std::fs::write(root.join("main.tex"), &source).unwrap();
    let driver = CompilerDriver::new(Some("internal".into()), Vec::new());
    let mut observed = Vec::new();
    for (rev, root_out) in [
        (1, build_root.clone()),
        (2, build_root.clone()),
        (1, root.join("clean-build")),
    ] {
        let outcome = driver
            .compile(CompileRequest {
                root: root.clone(),
                manifest: tex_world::ProjectManifest::discover(&root).unwrap(),
                toplevel: "main.tex".into(),
                rev,
                build_root: root_out.clone(),
                changed_files: vec!["main.tex".into()],
            })
            .await
            .unwrap();
        let pages: Vec<PageDisplayList> = serde_json::from_slice(
            &std::fs::read(root_out.join(format!("rev-{rev}/render-ir/page-display-list.json")))
                .unwrap(),
        )
        .unwrap();
        let aux: tex_aux::SemanticAux = serde_json::from_slice(
            &std::fs::read(root_out.join(format!("rev-{rev}/aux.json"))).unwrap(),
        )
        .unwrap();
        let label = aux.labels.iter().find(|label| label.key == "tail").unwrap();
        let actual_page = pages.iter().position(|page| page.ops.iter().any(|op| matches!(op, DrawOp::NamedDestination(destination) if destination.name == "tail"))).unwrap_or_else(|| {
            let document: serde_json::Value = serde_json::from_slice(&std::fs::read(root_out.join(format!("rev-{rev}/render-ir/document-ir.json"))).unwrap()).unwrap();
            panic!("missing tail destination; IR labels={}, page count={}, aux labels={:?}", document["labels"], pages.len(), aux.labels);
        }) as u32 + 1;
        assert!(actual_page > 1);
        assert_eq!(label.page, actual_page);
        assert_ne!(
            outcome.page_metadata.len(),
            pages.len(),
            "fixture must distinguish legacy text and presentation pagination"
        );
        observed.push((aux, pages));
    }
    assert_eq!(observed[0], observed[1]);
    assert_eq!(observed[1], observed[2]);
}

/// Compiles `main.tex` with the internal compiler and returns its pages.
async fn compile_pages(root: &Utf8PathBuf, rev: u64, source: &str) -> Vec<PageDisplayList> {
    std::fs::write(root.join("main.tex"), source).unwrap();
    let build_root = root.join(".latexd/build");
    CompilerDriver::new(Some("internal".into()), Vec::new())
        .compile(CompileRequest {
            root: root.clone(),
            manifest: tex_world::ProjectManifest::discover(root).unwrap(),
            toplevel: "main.tex".into(),
            rev,
            build_root: build_root.clone(),
            changed_files: vec!["main.tex".into()],
        })
        .await
        .unwrap();
    serde_json::from_slice(
        &std::fs::read(build_root.join(format!("rev-{rev}/render-ir/page-display-list.json")))
            .unwrap(),
    )
    .unwrap()
}

/// The visible lines of all pages without the folio. Bold runs are marked
/// with asterisks; runs whose baselines differ by at most 6pt (scripts) share
/// a line.
fn visible_lines(pages: &[PageDisplayList]) -> Vec<String> {
    let mut lines = Vec::<String>::new();
    for page in pages {
        let mut baseline = f32::MIN;
        let mut page_lines = Vec::<String>::new();
        for op in &page.ops {
            let DrawOp::TextRun(run) = op else { continue };
            if (run.origin.y - baseline).abs() > 6.0 {
                page_lines.push(String::new());
                baseline = run.origin.y;
            }
            let line = page_lines.last_mut().unwrap();
            if run.font.series == FontSeries::Bold && !run.text.trim().is_empty() {
                line.push_str(&format!("*{}*", run.text));
            } else {
                line.push_str(&run.text);
            }
        }
        page_lines.pop();
        lines.extend(page_lines);
    }
    lines
        .iter()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

#[tokio::test]
async fn preview_keeps_lists_displays_and_macro_headings() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let pages = compile_pages(
        &root,
        1,
        r"\documentclass{article}
\newcommand{\sect}[1]{\subsection{#1}}
\begin{document}
\sect{Macro title}
First.
\begin{itemize}\item one \item two\end{itemize}
Then \[a=b\] end.
\end{document}",
    )
    .await;
    assert_eq!(
        visible_lines(&pages),
        [
            "*1* *Macro title*",
            "First.",
            "- one",
            "- two",
            "Then",
            "a=b",
            "end."
        ]
    );
}

const LABELLED_ARTICLE: &str = r"\documentclass{article}
\newtheorem{thm}{Theorem}
\begin{document}
Intro text.
\section{First}\label{sec:first}
Body text
\begin{equation}\label{eq:one}x=y\end{equation}
after display.
\begin{thm}[Euler]\label{thm:one}Claim text.\end{thm}
Between.
\begin{proof}Proof text.\end{proof}
\begin{itemize}\item one\label{item:one} \item two\end{itemize}
\begin{figure}\begin{tabular}{l}cell\end{tabular}\caption{Shown}\label{fig:one}\end{figure}
\appendix
\section{Extra}\label{sec:extra}
\subsection{Deeper}
Last.
\end{document}";

#[tokio::test]
async fn labels_change_no_block_structure() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let labelled = visible_lines(&compile_pages(&root, 1, LABELLED_ARTICLE).await);
    let mut unlabelled_source = LABELLED_ARTICLE.to_string();
    for key in [
        "sec:first",
        "eq:one",
        "thm:one",
        "item:one",
        "fig:one",
        "sec:extra",
    ] {
        unlabelled_source = unlabelled_source.replace(&format!(r"\label{{{key}}}"), "");
    }
    assert!(!unlabelled_source.contains(r"\label"));
    let unlabelled = visible_lines(&compile_pages(&root, 2, &unlabelled_source).await);
    assert_eq!(labelled, unlabelled);
    let expected = [
        "Intro text.",
        "*1* *First*",
        "Body text",
        "x=y",
        "after display.",
        "Theorem 1 (Euler). Claim text.",
        "Between.",
        "Proof. Proof text.",
        "- one",
        "- two",
        "*A* *Extra*",
        "*A.1* *Deeper*",
        "Last.",
        "cell",
        "Figure 1: Shown",
    ];
    assert_eq!(labelled, expected, "{labelled:#?}");
}

#[tokio::test]
async fn preview_resolves_references_next_to_kept_blocks() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let source = LABELLED_ARTICLE.replace(
        "Last.",
        r"See \ref{sec:first}, \eqref{eq:one}, \ref{thm:one}, \ref{fig:one} and \ref{sec:extra}.",
    );
    let lines = visible_lines(&compile_pages(&root, 1, &source).await);
    assert!(
        lines.contains(&"See 1, (1), 1, 1 and A.".to_string()),
        "{lines:#?}"
    );
}

#[tokio::test]
async fn inline_bibliography_resolves_numeric_citations() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let source = r"\documentclass{article}
\newcommand{\entry}[2]{\bibitem{#1} #2}
\begin{document}
See \cite{first} and \cite{macro,lossy}, not \cite{hidden,comment}.
\begin{thebibliography}{9}
\iffalse
\bibitem{hidden} Hidden \unknowncommand entry.
\fi
% \bibitem{comment} Commented entry.
\bibitem{first} A. Author, \emph{First title}. \bibinfo{doi}{10.1/x}
\entry{macro}{Macro entry.}
\bibitem{lossy} \unknowncommand{B. Author}, Second title.
\end{thebibliography}
\end{document}";
    let pages = compile_pages(&root, 1, source).await;
    assert_eq!(
        visible_lines(&pages),
        [
            "See [1] and [2, 3], not [?, ?].",
            "[1] A. Author, First title. 10.1/x",
            "[2] Macro entry.",
            "[3] B. Author, Second title.",
        ]
    );
    let aux: tex_aux::SemanticAux =
        serde_json::from_slice(&std::fs::read(root.join(".latexd/build/rev-1/aux.json")).unwrap())
            .unwrap();
    assert_eq!(aux.bibliography.len(), 3);
    assert_eq!(aux.bibliography[0].text, "A. Author, First title. 10.1/x");
    assert_eq!(aux.bibliography_dois[0].doi, "10.1/x");

    let edited = source.replace(
        r"\bibitem{first}",
        "\\bibitem{zeroth} New entry.\n\\bibitem{first}",
    );
    let pages = compile_pages(&root, 2, &edited).await;
    assert_eq!(visible_lines(&pages)[0], "See [2] and [3, 4], not [?, ?].");
}

#[tokio::test]
async fn inline_natbib_entries_of_an_input_file_resolve_author_year() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    std::fs::write(
        root.join("refs.tex"),
        r"\begin{thebibliography}{9}
\bibitem[Bee(1999)]{bee} B. Bee. One title.
\bibitem[{Cee et~al.(2001)Cee, Dee, and Eff}]{cee} C. Cee. Other title.
\end{thebibliography}
",
    )
    .unwrap();
    let pages = compile_pages(
        &root,
        1,
        r"\documentclass{article}
\usepackage{natbib}
\begin{document}
\citet{bee} and \citep{cee}.
\input{refs}
\end{document}",
    )
    .await;
    let lines = visible_lines(&pages);
    assert_eq!(lines[0], "Bee (1999) and (Cee et al., 2001).", "{lines:?}");
}

#[tokio::test]
async fn labels_inside_captions_and_headings_resolve() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let pages = compile_pages(
        &root,
        1,
        r"\documentclass{article}
\begin{document}
\section{Intro\label{sec:intro}}
See \ref{sec:intro} and \ref{fig:one}.
\begin{figure}
\caption{\label{fig:one} A caption.}
\end{figure}
\end{document}",
    )
    .await;
    assert_eq!(
        visible_lines(&pages),
        ["*1* *Intro*", "See 1 and 1.", "Figure 1: A caption."]
    );
}

#[tokio::test]
async fn repeated_bibliography_keys_keep_the_printed_numbers() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let pages = compile_pages(
        &root,
        1,
        r"\documentclass{article}
\begin{document}
See \cite{first} and \cite{last}.
\begin{thebibliography}{9}
\bibitem{first} First entry.
\bibitem{twice} Second entry.
\bibitem{twice} Third entry.
\bibitem{last} Last entry.
\end{thebibliography}
\end{document}",
    )
    .await;
    assert_eq!(
        visible_lines(&pages),
        [
            "See [1] and [4].",
            "[1] First entry.",
            "[2] Second entry.",
            "[3] Third entry.",
            "[4] Last entry.",
        ]
    );
}

#[tokio::test]
async fn preview_keeps_the_notes_of_a_table() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let pages = compile_pages(
        &root,
        1,
        r"\documentclass{article}
\begin{document}
See Table \ref{tab}.
\begin{table}
\caption{Values.}\label{tab}
\begin{tabular}{l}cell\footnotemark[1]\end{tabular}
\footnotetext[1]{Taken from the data.}
\end{table}
\end{document}",
    )
    .await;
    let lines = visible_lines(&pages);
    assert!(
        lines.iter().any(|line| line == "1Taken from the data."),
        "{lines:#?}"
    );
}

#[tokio::test]
async fn preview_keeps_a_note_whose_mark_is_in_a_float() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let pages = compile_pages(
        &root,
        1,
        r"\documentclass{article}
\begin{document}
\section{Results\footnote{Not final.}}
\begin{table}
\begin{tabular}{l}cell\footnotemark\end{tabular}
\caption{Values.}
\end{table}
\footnotetext{Taken from the data.}
\end{document}",
    )
    .await;
    let lines = visible_lines(&pages);
    for expected in ["*1* *Results*", "1Not final.", "2Taken from the data."] {
        assert!(lines.iter().any(|line| line == expected), "{lines:#?}");
    }
}

#[tokio::test]
async fn percent_signs_cut_no_caption_heading_or_entry() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let pages = compile_pages(
        &root,
        1,
        r"\documentclass{article}
\newcommand{\sect}[1]{\section{#1}}
\begin{document}
\section{Up 50\% heading}
\section{Up $60\%$ heading}
\sect{Up 70\% heading}
Text.\label{key}
\begin{figure}\includegraphics{a}\caption{Up 80\% caption.}\end{figure}
\begin{figure}\includegraphics{a}\caption{Up $90\,\%$ caption.}\end{figure}
\begin{thebibliography}{1}
\bibitem{key} Up $95\%$ entry.
\end{thebibliography}
\end{document}",
    )
    .await;
    let text = visible_lines(&pages).join("\n").replace('*', "");
    for expected in [
        "1 Up 50% heading\n",
        "2 Up 60% heading\n",
        "3 Up 70% heading\nText.\n",
        "Figure 1: Up 80% caption.",
        "Figure 2: Up 90 % caption.",
        "[1] Up 95% entry.",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
}

#[tokio::test]
async fn nested_lists_and_displays_keep_their_place_in_an_item() {
    let temp = tempfile::tempdir().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let pages = compile_pages(
        &root,
        1,
        r"\documentclass{article}
\begin{document}
Start.
\begin{enumerate}
\item Alpha.
\item Beta.
\begin{itemize}
\item Inner.
\end{itemize}
Rest.
\item Gamma.
\[x=1\]
Delta.
\item Epsilon.
\begin{minipage}{5cm}Zeta.\end{minipage}
Eta.
\end{enumerate}
End.
\end{document}",
    )
    .await;
    assert_eq!(
        visible_lines(&pages),
        [
            "Start.",
            "1. Alpha.",
            "2. Beta.",
            "- Inner.",
            "Rest.",
            "3. Gamma.",
            "x=1",
            "Delta.",
            "4. Epsilon.",
            "Zeta.",
            "Eta.",
            "End.",
        ]
    );
}
