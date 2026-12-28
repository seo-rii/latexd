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
