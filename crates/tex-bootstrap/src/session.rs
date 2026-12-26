//! One in-process mini-kernel and at most one document preamble. No disk
//! checkpoints, scanner cursor or body state survive between revisions.
use super::*;
use std::collections::BTreeSet;
use tex_world::ProjectManifest;

/// The owning library or daemon must supply a fresh identity whenever the
/// captured namespace, any non-entry input, or the engine environment changes.
/// The entry file's executed prefix and all materialized mounts are compared
/// here, after any semantic-aux rewriting.
#[derive(Default)]
pub struct ProjectSession {
    kernel: Option<Box<VmSnapshot>>,
    state: SessionState,
}

#[derive(Default)]
pub(super) struct SessionState {
    pub prefix: Option<Box<Prefix>>,
    pub work: ReusedWork,
    pub stream_inputs: BTreeSet<Utf8PathBuf>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReusedWork {
    pub dispatched_tokens: u64,
    pub prefix_bytes: u64,
    pub restores: usize,
}

pub(super) struct Prefix {
    pub stream_inputs: BTreeSet<Utf8PathBuf>,
    pub manifest: ProjectManifest,
    pub resolver: [u8; 32],
    pub source: String,
    pub mounts: BTreeMap<Utf8PathBuf, String>,
    pub checkpoint: ProjectReplayCheckpoint,
    pub transcript: Vec<String>,
    pub diagnostics: Vec<VmDiagnostic>,
    pub output: String,
    pub module_checkpoints: Vec<VmModuleCheckpoint>,
    pub dispatched_tokens: u64,
}

impl Prefix {
    pub fn matches(
        &self,
        world: &ProjectWorld,
        resolver: [u8; 32],
        source: &str,
        mounts: &BTreeMap<Utf8PathBuf, String>,
    ) -> bool {
        self.resolver == resolver
            && self.manifest == world.manifest
            && self.source == source
            && self.mounts.iter().eq(mounts
                .iter()
                .filter(|(path, _)| **path != self.checkpoint.resume_path))
    }
}

impl ProjectSession {
    /// Drop project state on publication gaps or failed builds. The built-in
    /// format is independent of all user inputs.
    pub fn invalidate(&mut self) {
        self.state = SessionState::default();
    }

    pub fn take_reused_work(&mut self) -> ReusedWork {
        std::mem::take(&mut self.state.work)
    }

    /// Drain reads across the revision's aux passes, including reads that
    /// happened in a restored preamble. Body-only reads expire on each drain.
    pub fn take_stream_inputs(&mut self) -> BTreeSet<Utf8PathBuf> {
        std::mem::take(&mut self.state.stream_inputs)
    }

    pub fn run_pdf(
        &mut self,
        world: &ProjectWorld,
        resolver: [u8; 32],
        mounts: &BTreeMap<Utf8PathBuf, String>,
    ) -> Result<(ProjectPdfBuild, ProjectReplayCheckpoint)> {
        let kernel = self
            .kernel
            .get_or_insert_with(|| Box::new(compile_mini_kernel_snapshot()));
        let (run, checkpoint) =
            run_project_with_session(world, kernel, mounts, Some((&mut self.state, resolver)))?;
        Ok((build_project_pdf_from_run(run), checkpoint))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tex_vm::work_metrics::VmWorkMeter;

    #[test]
    fn a_preamble_reading_the_entry_as_a_stream_cannot_reuse_its_old_body() {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(directory.path().to_owned()).unwrap();
        let mut session = ProjectSession::default();
        let kernel = compile_mini_kernel_snapshot();
        for body in ["First", "Second"] {
            let source = format!(
                "\\newread\\stream\\openin\\stream={{main.tex}}\
                 \\readline\\stream to\\discard\\readline\\stream to\\word\
                 \\closein\\stream\\begin{{document}}\n{body}\n\\word\\end{{document}}"
            );
            fs::write(root.join("main.tex"), &source).unwrap();
            let world = ProjectWorld::load(root.clone()).unwrap();
            let actual = session.run_pdf(&world, [0; 32], &BTreeMap::new()).unwrap();
            let expected =
                run_project_pdf_from_base_snapshot_with_mounts(&world, &kernel, &BTreeMap::new())
                    .unwrap();
            assert_eq!(session.take_reused_work(), ReusedWork::default());
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn restored_execution_matches_all_cold_effects_and_counts_dispatches() {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(directory.path().to_owned()).unwrap();
        fs::write(root.join("main.tex"), "").unwrap();
        let world = ProjectWorld::load(root.clone()).unwrap();
        for preamble in [
            r"\documentclass{article}\def\word{Title}",
            r"\documentclass{article}\input{defs.sty}\title{\word}\author{Author}",
            r"\documentclass{article}\def\word{Title}\message{setup}Prefix ",
        ] {
            let mut session = ProjectSession::default();
            let mut mounts = BTreeMap::from([("defs.sty".into(), r"\def\word{Title}".to_string())]);
            let kernel = compile_mini_kernel_snapshot();
            for (i, body) in [r"\maketitle A", r"\section{Section} B $x$", r"\word C", "D"]
                .iter()
                .enumerate()
            {
                let source = format!(r"{preamble}\begin{{document}}{body}\end{{document}}");
                mounts.insert("main.tex".into(), source.clone());
                let resolver = [u8::from(i == 3); 32];
                let meter = VmWorkMeter::start();
                let actual = session.run_pdf(&world, resolver, &mounts).unwrap();
                let work = session.take_reused_work();
                let warm = meter.snapshot();
                drop(meter);
                let meter = VmWorkMeter::start();
                let expected =
                    run_project_pdf_from_base_snapshot_with_mounts(&world, &kernel, &mounts)
                        .unwrap();
                assert_eq!(actual, expected, "{source}");
                if matches!(i, 1 | 2) {
                    assert_eq!(work.restores, 1);
                    assert_eq!(work.prefix_bytes, document_body_start(&source) as u64);
                    assert!(work.dispatched_tokens > 0);
                    assert_eq!(
                        warm.dispatched_tokens + work.dispatched_tokens,
                        meter.snapshot().dispatched_tokens
                    );
                } else {
                    assert_eq!(work, ReusedWork::default());
                }
            }
        }
    }
}
