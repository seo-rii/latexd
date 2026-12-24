//! The daemon's build loop on top of an installed TeX engine.
//!
//! Needs TeX Live: `cargo test -p latexd native_ -- --ignored`.

use super::*;
use std::fs;
use tokio::time::timeout;

struct Daemon {
    _directory: tempfile::TempDir,
    root: Utf8PathBuf,
    state: Arc<AppState>,
    changes: mpsc::UnboundedSender<Vec<Utf8PathBuf>>,
    received: broadcast::Receiver<ServerMsg>,
}

struct Commit {
    rev: u64,
    drafts: Vec<Vec<hmr_protocol::PagePreviewArtifact>>,
    ops: Vec<hmr_protocol::PagePatchOp>,
    diagnostics: Vec<Diagnostic>,
}

impl Daemon {
    fn start(files: &[(&str, &str)]) -> Self {
        Self::start_with(files, |root| tex_world::ProjectWorld::load(root).unwrap())
    }

    fn start_with(
        files: &[(&str, &str)],
        load: impl Fn(Utf8PathBuf) -> tex_world::ProjectWorld,
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(directory.path().to_owned()).unwrap();
        for (path, contents) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        let build_root = root.join(".latexd/build");
        let artifacts_root = root.join(".latexd/artifacts");
        fs::create_dir_all(&build_root).unwrap();
        fs::create_dir_all(&artifacts_root).unwrap();
        let (events, received) = broadcast::channel(256);
        let state = Arc::new(AppState {
            root: root.clone(),
            build_root,
            artifacts_root,
            world: load(root.clone()),
            compiler: CompilerDriver::new(None, Vec::new()).with_preview_artifacts(),
            tile_renderer: TileRendererConfig::Mock,
            editor_bridge: None,
            raster_cache: RwLock::new(BTreeMap::new()),
            inflight_rasters: RwLock::new(BTreeMap::new()),
            build_cache: RwLock::new(BuildCache::default()),
            live: RwLock::new(LivePreviewState::default()),
            events,
        });
        let (changes, rx) = mpsc::unbounded_channel();
        tokio::spawn(state.clone().run_build_loop(rx));
        Self {
            _directory: directory,
            root,
            state,
            changes,
            received,
        }
    }

    fn save(&self, path: &str, contents: &str) {
        fs::write(self.root.join(path), contents).unwrap();
        self.changes.send(vec![path.into()]).unwrap();
    }

    async fn next(&mut self) -> ServerMsg {
        timeout(Duration::from_secs(60), self.received.recv())
            .await
            .expect("the daemon answers")
            .unwrap()
    }

    async fn committed(&mut self) -> Commit {
        let mut diagnostics = Vec::new();
        let mut drafts = Vec::new();
        loop {
            match self.next().await {
                ServerMsg::PreviewDraft { page_artifacts, .. } => drafts.push(page_artifacts),
                ServerMsg::Diagnostics { items, .. } => diagnostics = items,
                ServerMsg::PreviewCommitted {
                    new_preview_rev,
                    ops,
                    ..
                } => {
                    return Commit {
                        rev: new_preview_rev,
                        drafts,
                        ops,
                        diagnostics,
                    };
                }
                ServerMsg::BuildFinished { success: false, .. } => {
                    panic!("the build failed: {diagnostics:?}")
                }
                _ => {}
            }
        }
    }

    fn build_meta(&self, rev: u64) -> serde_json::Value {
        let path = self
            .state
            .build_root
            .join(format!("rev-{rev}/build-meta.json"));
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }
}

/// One section per page, with links between pages in both directions.
fn linked_pages(count: usize) -> String {
    let sections = (0..count)
        .map(|index| {
            format!(
                "\\section{{Topic {index}}}\\label{{s{index}}}\nBody of {index}, before \
                 \\ref{{s{}}} and \\cite{{book}}.\n$x_{index}^2$\n\\newpage\n",
                (index + 1) % count
            )
        })
        .collect::<String>();
    format!(
        "\\documentclass{{article}}\n\\usepackage{{hyperref}}\n\\begin{{document}}\n{sections}\
         \\begin{{thebibliography}}{{1}}\\bibitem{{book}} A book.\\end{{thebibliography}}\n\
         \\end{{document}}\n"
    )
}

#[tokio::test]
#[ignore = "requires installed pdflatex"]
async fn native_edits_replace_only_the_pages_they_change() {
    let source = linked_pages(8);
    let mut daemon = Daemon::start(&[("paper.tex", &source)]);
    daemon.save("paper.tex", &source);
    let first = daemon.committed().await;
    let before = daemon.state.live.read().await.page_metadata.clone();
    assert_eq!(before.len(), 9);

    // `Q` and `!` are new to the font subsets that all pages share.
    let edited = source.replace("Body of 5,", "Quite new!");
    daemon.save("paper.tex", &edited);
    let second = daemon.committed().await;
    let after = daemon.state.live.read().await.page_metadata.clone();
    let changed = (0..9)
        .filter(|index| before[*index].content_hash != after[*index].content_hash)
        .collect::<Vec<_>>();
    assert_eq!(changed, [5], "links and shared fonts must not spread edits");
    assert_eq!(second.ops.len(), 1);
    assert!(matches!(
        second.ops[0],
        hmr_protocol::PagePatchOp::ReplacePage { index: 5, .. }
    ));
    for page in &after {
        assert!(
            daemon
                .state
                .build_root
                .join(&page.pdf_artifact_path)
                .is_file()
        );
        let owner = format!(
            "rev-{}/",
            if page.index == 5 {
                second.rev
            } else {
                first.rev
            }
        );
        assert!(page.pdf_artifact_path.as_str().starts_with(&owner));
    }
    let meta = daemon.build_meta(second.rev);
    assert_eq!(meta["renderer_reused_page_count"], 8);
    assert_eq!(meta["native"]["converged"], true);
    if checkpoints() {
        assert!(meta["native"]["passes_us"][0][0].as_u64().unwrap() > 0);
    }

    // The source map follows the edited line to its page and back.
    let pages: Vec<PageSyncMapArtifact> = serde_json::from_slice(
        &fs::read(
            daemon
                .state
                .build_root
                .join(format!("rev-{}/page-syncmap.json", second.rev)),
        )
        .unwrap(),
    )
    .unwrap();
    let start = edited.find("Quite new!").unwrap() as u32;
    let hits = pages
        .iter()
        .filter(|page| page.items.iter().any(|item| item.start_utf8 == start))
        .map(|page| page.index)
        .collect::<Vec<_>>();
    assert_eq!(hits, [5]);
    assert!(
        pages[5]
            .items
            .iter()
            .all(|item| { item.left_px < item.right_px && item.bottom_px <= pages[5].height_pt })
    );
}

#[tokio::test]
#[ignore = "requires installed pdflatex"]
async fn native_builds_with_errors_are_published_with_their_location() {
    let source = linked_pages(3);
    let mut daemon = Daemon::start(&[("main.tex", &source)]);
    daemon.save("main.tex", &source);
    daemon.committed().await;
    daemon.save("main.tex", &source.replace("Body of 1,", "\\oops of 1,"));
    let commit = daemon.committed().await;
    let error = commit
        .diagnostics
        .iter()
        .find(|item| item.level == DiagnosticLevel::Error)
        .expect("the error is reported next to the page");
    assert_eq!(error.file.as_deref(), Some("main.tex"));
    let line = source.lines().position(|line| line.contains("Body of 1,"));
    assert_eq!(error.line, line.map(|line| line as u32 + 1));
    assert_eq!(daemon.state.live.read().await.page_metadata.len(), 4);

    // Without any page the last good preview stays.
    daemon.save(
        "main.tex",
        "\\documentclass{article}\\begin{document}\\end{document}",
    );
    loop {
        if let ServerMsg::BuildFinished { success, .. } = daemon.next().await
            && !success
        {
            break;
        }
    }
    let live = daemon.state.live.read().await;
    assert_eq!(live.snapshot.last_applied_rev, commit.rev);
    assert!(!live.snapshot.diagnostics.is_empty());
}

#[tokio::test]
#[ignore = "requires installed pdflatex"]
async fn native_builds_show_the_document_that_the_user_chooses() {
    let supplement = linked_pages(2);
    let mut daemon = Daemon::start_with(
        &[
            ("main.tex", &linked_pages(5)),
            ("supplement.tex", &supplement),
        ],
        |root| tex_world::ProjectWorld::load_document(root, "supplement.tex".into()).unwrap(),
    );
    daemon.save("supplement.tex", &supplement);
    daemon.committed().await;
    assert_eq!(daemon.state.live.read().await.page_metadata.len(), 3);

    // Every build reads the project again.
    let edited = supplement.replace("Body of 1,", "Quite new!");
    daemon.save("supplement.tex", &edited);
    let commit = daemon.committed().await;
    assert_eq!(daemon.state.live.read().await.page_metadata.len(), 3);
    assert_eq!(commit.ops.len(), 1);
}

#[tokio::test]
#[ignore = "requires installed pdflatex"]
async fn native_builds_name_files_in_directories_like_urls() {
    let source = "\\documentclass{article}\\begin{document}\\input{parts/one}\\end{document}\n";
    let mut daemon = Daemon::start(&[("main.tex", source), ("parts/one.tex", "Text.\n")]);
    daemon.save("parts/one.tex", "Text.\n\n\\oops\n");
    let commit = daemon.committed().await;
    let error = commit
        .diagnostics
        .iter()
        .find(|item| item.level == DiagnosticLevel::Error)
        .expect("the error is reported");
    assert_eq!(
        (error.file.as_deref(), error.line),
        (Some("parts/one.tex"), Some(3))
    );
    let live = daemon.state.live.read().await;
    let snapshot = &live.snapshot.source_snapshot;
    assert!(snapshot.iter().any(|file| file.file == "parts/one.tex"));
}

#[tokio::test]
#[ignore = "requires installed pdflatex"]
async fn native_builds_read_files_that_a_manifest_calls_ignored() {
    let manifest = r#"{"spec_version": 1, "sources": [
        {"filename": "paper.tex", "usage": "toplevel"},
        {"filename": "figure.md5", "usage": "ignore"}
    ], "process": {"compiler": "pdflatex"}}"#;
    let source = "\\documentclass{article}\\begin{document}One.\n\
                  \\IfFileExists{figure.md5}{\\newpage Two.}{}\\end{document}\n";
    let mut daemon = Daemon::start(&[
        ("00README.json", manifest),
        ("paper.tex", source),
        ("figure.md5", "made in advance"),
    ]);
    daemon.save("paper.tex", source);
    daemon.committed().await;
    assert_eq!(daemon.state.live.read().await.page_metadata.len(), 2);
}

#[tokio::test]
#[ignore = "requires installed pdflatex"]
async fn native_builds_stop_when_their_input_changes_again() {
    let source = linked_pages(3);
    let mut daemon = Daemon::start(&[("main.tex", &source)]);
    daemon.save("main.tex", &source);
    let first = daemon.committed().await;

    // This revision would only end at the engine's time limit.
    daemon.save(
        "main.tex",
        &source.replace("Body of 1,", "\\loop\\iftrue\\repeat"),
    );
    loop {
        if let ServerMsg::BuildStarted { rev, .. } = daemon.next().await
            && rev > first.rev
        {
            break;
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Unrelated files do not interrupt a build.
    daemon.save("main.tex.swp", "editor state");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(daemon.state.live.read().await.snapshot.building);

    daemon.save("main.tex", &source.replace("Body of 1,", "Text of 1,"));
    let commit = timeout(Duration::from_secs(20), daemon.committed())
        .await
        .expect("the endless build was stopped");
    assert_eq!(commit.rev, first.rev + 2);
}

#[tokio::test]
#[ignore = "requires installed pdflatex"]
async fn native_previews_keep_up_with_constant_edits() {
    // Every build is outdated before it ends, but some still have to appear.
    let slow = |step: usize| {
        linked_pages(2).replace(
            "Body of 1,",
            &format!(
                "\\newcount\\n \\loop\\advance\\n by1 \\ifnum\\n<6000000 \\repeat Step {step},"
            ),
        )
    };
    let mut daemon = Daemon::start(&[("main.tex", &slow(0))]);
    daemon.save("main.tex", &slow(0));
    let first = daemon.committed().await;
    let root = daemon.root.clone();
    let changes = daemon.changes.clone();
    let typing = tokio::spawn(async move {
        for step in 1.. {
            fs::write(root.join("main.tex"), slow(step)).unwrap();
            changes.send(vec!["main.tex".into()]).unwrap();
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    });
    let commit = timeout(Duration::from_secs(40), daemon.committed()).await;
    typing.abort();
    assert!(commit.expect("a preview is published while typing").rev > first.rev);
}

/// Whether edits start from checkpoints. Without waiting, the first builds may do without them.
fn checkpoints() -> bool {
    let program = which::which("pdflatex").unwrap();
    tex_native_session::wait_for_checkpoints(camino::Utf8Path::from_path(&program).unwrap())
}

/// Pages that keep the engine busy for a while each.
fn slow_pages(count: usize) -> String {
    linked_pages(count)
        .replace(
            "\\begin{document}",
            "\\newcount\\n \\def\\work{\\n=0 \\loop\\advance\\n by1 \\ifnum\\n<800000 \\repeat}\n\
             \\begin{document}",
        )
        .replace("Body of", "\\work Body of")
}

#[tokio::test]
#[ignore = "requires installed pdflatex"]
async fn native_drafts_show_the_edited_page_before_the_build_ends() {
    if !checkpoints() {
        return;
    }
    let source = slow_pages(16)
        .replace("\\def\\work", "\\def\\later{}\\def\\work")
        .replace("Body of 14,", "\\later Body of 14,");
    let mut daemon = Daemon::start(&[("main.tex", &source)]);
    daemon.save("main.tex", &source);
    let first = daemon.committed().await;
    assert!(!first.drafts.is_empty(), "a slow first build shows pages");
    let before = daemon.state.live.read().await.page_metadata.clone();

    daemon.save("main.tex", &source.replace("Body of 1,", "New text 1,"));
    let second = daemon.committed().await;
    let after = daemon.state.live.read().await.page_metadata.clone();
    let draft = second.drafts.first().expect("a slow edit shows a draft");
    assert_eq!(draft.len(), before.len());
    for (index, page) in draft.iter().enumerate() {
        // Only the edited page is new, and it is already the final one.
        let expected = if index == 1 { &after } else { &before };
        assert_eq!(page.page_id, expected[index].page_id, "page {index}");
        let file = page.pdf_url.strip_prefix("/artifacts/rev/").unwrap();
        assert!(
            daemon
                .state
                .build_root
                .join(format!("rev-{file}"))
                .is_file(),
            "{file} is served"
        );
    }
    assert_ne!(after[1].page_id, before[1].page_id);

    // The second pass of an edit shows its first pages before the later pages of
    // the first pass, not before those of the revision before the edit.
    let source = source
        .replace("Body of 14,", "Body of 14 moved,")
        .replace("Body of 1,", "\\pageref{late} Body of 1,")
        .replace("\\end{document}", "\\label{late}\\end{document}");
    daemon.save("main.tex", &source);
    let _ = daemon.committed().await;
    let before = daemon.state.live.read().await.page_metadata.clone();
    let longer = source.replace("\\label{late}", "\\newpage\\work Last page.\\label{late}");
    daemon.save("main.tex", &longer);
    let second = daemon.committed().await;
    let after = daemon.state.live.read().await.page_metadata.clone();
    let after_ids = after.iter().map(|page| &page.page_id).collect::<Vec<_>>();
    assert_eq!(after.len(), before.len() + 1);
    assert_ne!(after[1].page_id, before[1].page_id);
    let early = second
        .drafts
        .iter()
        .filter(|draft| draft[1].page_id == after[1].page_id);
    let mut count = 0;
    for draft in early {
        assert!(
            draft
                .iter()
                .map(|page| &page.page_id)
                .eq(after_ids.iter().copied())
        );
        count += 1;
    }
    assert!(count > 0, "the new page number is not shown early");

    // A failed build takes its drafts back.
    let fatal = "\\gdef\\later{\\input missing-file }Lost text 1,";
    daemon.save("main.tex", &longer.replace("Body of 1,", fatal));
    let mut drafted = false;
    loop {
        match daemon.next().await {
            ServerMsg::PreviewDraft { .. } => drafted = true,
            ServerMsg::PreviewResyncRequired { preview_rev } => {
                assert!(drafted);
                assert_eq!(preview_rev, second.rev);
                break;
            }
            ServerMsg::PreviewCommitted { .. } => panic!("a fatal error was published"),
            _ => {}
        }
    }
    assert_eq!(
        daemon.state.live.read().await.page_metadata,
        after,
        "the published preview is untouched"
    );
}

#[tokio::test]
#[ignore = "requires installed pdflatex, xelatex, latex, dvips and ghostscript"]
async fn native_builds_change_to_the_engine_that_a_package_needs() {
    let source = |text: &str| {
        let pages = (0..6)
            .map(|index| format!("Page {index} of the {text}.\n\\newpage\n"))
            .collect::<String>();
        format!(
            "\\documentclass{{article}}\n\\usepackage{{house}}\n\\begin{{document}}\n{pages}\
             \\end{{document}}\n"
        )
    };
    // The document does not show what this file loads.
    let mut daemon = Daemon::start(&[
        ("main.tex", &source("first text")),
        ("house.sty", "\\RequirePackage{fontspec}\n"),
    ]);
    let banner = |daemon: &Daemon, rev: u64| {
        let transcript = daemon.state.build_root.join(format!("rev-{rev}/main.log"));
        let transcript = fs::read_to_string(transcript).unwrap();
        transcript.split(',').next().unwrap().to_owned()
    };
    daemon.save("main.tex", &source("first text"));
    let first = daemon.committed().await;
    assert_eq!(banner(&daemon, first.rev), "This is XeTeX");
    assert!(first.diagnostics.is_empty(), "{:?}", first.diagnostics);

    // The next build does not try the other engine again.
    daemon.save("main.tex", &source("second text"));
    let second = daemon.committed().await;
    assert_eq!(banner(&daemon, second.rev), "This is XeTeX");
    #[cfg(target_os = "linux")]
    {
        let meta = daemon.build_meta(second.rev);
        let resumed = meta["native"]["passes_us"][0][0].as_u64();
        assert!(resumed.is_some_and(|resumed| resumed > 0), "{meta}");
    }

    // Another setup may need another engine.
    daemon.save("house.sty", "\\RequirePackage[dvips]{hyperref}\n");
    let third = daemon.committed().await;
    let transcript = daemon
        .state
        .build_root
        .join(format!("rev-{}/main.log", third.rev));
    let transcript = fs::read_to_string(transcript).unwrap();
    assert!(transcript.contains("Output written on main.dvi"));
    assert!(third.diagnostics.is_empty(), "{:?}", third.diagnostics);
    daemon.save("house.sty", "\\RequirePackage{hyperref}\n");
    let last = daemon.committed().await;
    assert_eq!(banner(&daemon, last.rev), "This is pdfTeX");
}
