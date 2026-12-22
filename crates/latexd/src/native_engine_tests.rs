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
    ops: Vec<hmr_protocol::PagePatchOp>,
    diagnostics: Vec<Diagnostic>,
}

impl Daemon {
    fn start(files: &[(&str, &str)]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(directory.path().to_owned()).unwrap();
        for (path, contents) in files {
            fs::write(root.join(path), contents).unwrap();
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
            world: tex_world::ProjectWorld::load(root.clone()).unwrap(),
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
        loop {
            match self.next().await {
                ServerMsg::Diagnostics { items, .. } => diagnostics = items,
                ServerMsg::PreviewCommitted {
                    new_preview_rev,
                    ops,
                    ..
                } => {
                    return Commit {
                        rev: new_preview_rev,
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
    if tex_native_session::checkpoints_supported() {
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
