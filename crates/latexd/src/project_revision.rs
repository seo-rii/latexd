use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use tempfile::TempDir;
use tex_world::ProjectManifest;

/// A private copy of project-local inputs. Compiler reads, cache hashes and
/// preview source text all refer to the bytes captured here, never a later save.
/// The package tree outside the project remains an engine environment dependency.
#[derive(Debug)]
pub(crate) struct ProjectRevision {
    _directory: TempDir,
    pub root: Utf8PathBuf,
    pub manifest: ProjectManifest,
    pub hashes: Arc<BTreeMap<Utf8PathBuf, String>>,
    pub paths: BTreeSet<Utf8PathBuf>,
    pub sources: BTreeMap<Utf8PathBuf, String>,
    /// Identity of each captured live file and of its private copy.
    stamps: BTreeMap<Utf8PathBuf, (FileStamp, FileStamp)>,
}

/// File times can be this coarse, so a younger file may change again without
/// changing its stamp.
const STAMP_RESOLUTION: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 2000 });

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    length: u64,
    modified: SystemTime,
    /// Device, inode and change time where the platform has them.
    identity: Option<(u64, u64, i64, i64)>,
}

impl FileStamp {
    fn new(metadata: &fs::Metadata) -> Option<Self> {
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            Some((
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ))
        };
        #[cfg(not(unix))]
        let identity = None;
        Some(Self {
            length: metadata.len(),
            modified: metadata.modified().ok()?,
            identity,
        })
    }

    fn is_settled(&self, now: SystemTime) -> bool {
        now.duration_since(self.modified)
            .is_ok_and(|age| age > STAMP_RESOLUTION)
            && self.identity.is_none_or(|(_, _, seconds, nanoseconds)| {
                let changed = Duration::new(seconds.max(0) as u64, nanoseconds as u32);
                now.duration_since(SystemTime::UNIX_EPOCH + changed)
                    .is_ok_and(|age| age > STAMP_RESOLUTION)
            })
    }

    /// Linking a file changes its change time, but not its content.
    fn is_same_content(&self, other: &Self) -> bool {
        self.length == other.length
            && self.modified == other.modified
            && self.identity.map(|(device, inode, ..)| (device, inode))
                == other.identity.map(|(device, inode, ..)| (device, inode))
    }
}

impl ProjectRevision {
    /// Cwd isolation cannot redirect absolute TeX inputs. Refuse a recorded read
    /// of the live project rather than publish it with a snapshot-based hash.
    pub async fn validate_recorded_inputs(
        &self,
        live_root: &Utf8Path,
        revision_dir: &Utf8Path,
        toplevel: &Utf8Path,
    ) -> Result<()> {
        let root_prefix = format!("{live_root}/");
        for name in [
            format!("{}.fls", toplevel.file_stem().unwrap_or("main")),
            "deps.mk".into(),
        ] {
            let contents = match tokio::fs::read_to_string(revision_dir.join(&name)).await {
                Ok(contents) => contents,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error).context("failed to read compiler input trace"),
            };
            let records = if name.ends_with(".fls") {
                contents
                    .lines()
                    .filter_map(|line| line.strip_prefix("INPUT "))
                    .collect::<Vec<_>>()
            } else {
                contents
                    .split_once(':')
                    .map(|(_, inputs)| vec![inputs])
                    .unwrap_or_default()
            };
            for record in records {
                for (start, _) in record.match_indices(&root_prefix) {
                    let relative = &record[start + root_prefix.len()..];
                    // Snapshot inputs and generated aux/output are private build data.
                    if !relative.starts_with(".latexd/") {
                        bail!(
                            "compiler input trace references the live project outside the input snapshot; use project-relative inputs"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub async fn capture(root: &Utf8Path, build_root: &Utf8Path) -> Result<Self> {
        Self::capture_after(root, build_root, None, None).await
    }

    /// Files that did not change since `previous` are linked from its snapshot
    /// instead of being read, hashed and copied again. The user can name the `main` file.
    pub async fn capture_after(
        root: &Utf8Path,
        build_root: &Utf8Path,
        main: Option<&Utf8Path>,
        previous: Option<Arc<Self>>,
    ) -> Result<Self> {
        let root = root.to_owned();
        let main = main.map(Utf8Path::to_owned);
        let build_root = build_root.to_owned();
        tokio::task::spawn_blocking(move || {
            fs::create_dir_all(&build_root)?;
            let directory = tempfile::Builder::new()
                .prefix("input-")
                .tempdir_in(&build_root)?;
            let snapshot_root = Utf8PathBuf::from_path_buf(directory.path().to_owned())
                .map_err(|_| anyhow::anyhow!("input snapshot path is not UTF-8"))?;
            let mut hashes = BTreeMap::new();
            let mut paths = BTreeSet::new();
            let mut sources = BTreeMap::new();
            let mut stamps = BTreeMap::new();
            let now = SystemTime::now();
            let excluded_build_root = fs::canonicalize(&build_root)?;
            let mut queue = vec![(Utf8PathBuf::new(), BTreeSet::new())];
            while let Some((relative, mut ancestors)) = queue.pop() {
                let source = root.join(&relative);
                let canonical = fs::canonicalize(&source)
                    .with_context(|| format!("failed to resolve snapshot input {relative}"))?;
                if !ancestors.insert(canonical.clone()) {
                    bail!("cyclic directory link in snapshot input {relative}");
                }
                fs::create_dir_all(snapshot_root.join(&relative))?;
                for entry in fs::read_dir(&source)? {
                    let entry = entry?;
                    let name = entry
                        .file_name()
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("input file name is not UTF-8"))?;
                    if relative.as_str().is_empty() && matches!(name.as_str(), ".latexd" | ".git") {
                        continue;
                    }
                    // The viewer sees these names, so Windows separators must not appear.
                    let path = if relative.as_str().is_empty() {
                        name.into()
                    } else {
                        Utf8PathBuf::from(format!("{relative}/{name}"))
                    };
                    let input = root.join(&path);
                    let metadata = match fs::metadata(&input) {
                        Ok(metadata) => metadata,
                        // A disappeared input or dangling link remains absent in this revision.
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(error) => {
                            return Err(error)
                                .with_context(|| format!("failed to snapshot {path}"));
                        }
                    };
                    let canonical_input = fs::canonicalize(&input)?;
                    if canonical_input.starts_with(&excluded_build_root) {
                        continue;
                    }
                    paths.insert(path.clone());
                    if metadata.is_dir() {
                        queue.push((path, ancestors.clone()));
                    } else if metadata.is_file() {
                        let destination = snapshot_root.join(&path);
                        let stamp = FileStamp::new(&metadata);
                        if let (Some(previous), Some(stamp)) = (&previous, stamp)
                            && stamp.is_settled(now)
                            && let Some(copy) = previous.reuse(&path, &stamp, &destination)
                        {
                            hashes.insert(path.clone(), previous.hashes[&path].clone());
                            if let Some(text) = previous.sources.get(&path) {
                                sources.insert(path.clone(), text.clone());
                            }
                            stamps.insert(path, (stamp, copy));
                            continue;
                        }
                        let bytes = fs::read(&input)
                            .with_context(|| format!("failed to snapshot {path}"))?;
                        hashes.insert(path.clone(), blake3::hash(&bytes).to_hex().to_string());
                        if let Ok(text) = String::from_utf8(bytes.clone()) {
                            sources.insert(path.clone(), text);
                        } else if path
                            .extension()
                            .is_some_and(|ext| matches!(ext, "tex" | "sty" | "cls" | "bbl" | "bib"))
                        {
                            sources
                                .insert(path.clone(), String::from_utf8_lossy(&bytes).into_owned());
                        }
                        fs::write(&destination, bytes)?;
                        fs::set_permissions(&destination, metadata.permissions())?;
                        // A write during the capture must not look like this one.
                        if let (Some(stamp), Some(copy)) = (
                            stamp.filter(|stamp| {
                                fs::metadata(&input).ok().as_ref().and_then(FileStamp::new)
                                    == Some(*stamp)
                            }),
                            FileStamp::new(&fs::metadata(&destination)?),
                        ) {
                            stamps.insert(path, (stamp, copy));
                        }
                    } else {
                        bail!("snapshot input is not a regular file or directory: {path}");
                    }
                }
            }
            let manifest = ProjectManifest::discover_document(&snapshot_root, main.as_deref())?;
            Ok(Self {
                _directory: directory,
                root: snapshot_root,
                manifest,
                hashes: Arc::new(hashes),
                paths,
                sources,
                stamps,
            })
        })
        .await
        .context("input snapshot task failed")?
    }

    /// Links this snapshot's copy of an unchanged file to `destination`.
    fn reuse(
        &self,
        path: &Utf8Path,
        live: &FileStamp,
        destination: &Utf8Path,
    ) -> Option<FileStamp> {
        let (captured, copy) = self.stamps.get(path)?;
        if captured != live {
            return None;
        }
        fs::hard_link(self.root.join(path), destination).ok()?;
        // A compiler may have written into its input directory.
        let linked = FileStamp::new(&fs::metadata(destination).ok()?)?;
        if linked.is_same_content(copy) {
            Some(linked)
        } else {
            let _ = fs::remove_file(destination);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn snapshot_rejects_recorded_absolute_live_inputs() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        fs::write(root.join("main.tex"), "source").unwrap();
        let revision = ProjectRevision::capture(root, &root.join(".latexd/build"))
            .await
            .unwrap();
        let rev_dir = root.join(".latexd/build/rev-1");
        fs::create_dir_all(&rev_dir).unwrap();
        fs::write(
            rev_dir.join("main.fls"),
            format!("INPUT {}/main.tex\n", revision.root),
        )
        .unwrap();
        revision
            .validate_recorded_inputs(root, &rev_dir, Utf8Path::new("main.tex"))
            .await
            .unwrap();
        fs::write(
            rev_dir.join("main.fls"),
            format!("INPUT {root}/chapter.tex\n"),
        )
        .unwrap();
        assert!(
            revision
                .validate_recorded_inputs(root, &rev_dir, Utf8Path::new("main.tex"))
                .await
                .is_err()
        );
        fs::remove_file(rev_dir.join("main.fls")).unwrap();
        fs::write(
            rev_dir.join("deps.mk"),
            format!("{rev_dir}/main.pdf: {root}/chapter.tex\n"),
        )
        .unwrap();
        assert!(
            revision
                .validate_recorded_inputs(root, &rev_dir, Utf8Path::new("main.tex"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn snapshot_keeps_source_and_assets_after_live_edits_and_deletion() {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(directory.path()).unwrap();
        fs::write(root.join("main.tex"), "before").unwrap();
        fs::write(root.join("figure.png"), [0, 255, 1, 2]).unwrap();
        fs::create_dir_all(root.join(".latexd/build/rev-1")).unwrap();
        fs::write(root.join(".latexd/build/rev-1/old.pdf"), "old output").unwrap();
        let revision = ProjectRevision::capture(root, &root.join(".latexd/build"))
            .await
            .unwrap();
        fs::write(root.join("main.tex"), "after").unwrap();
        fs::remove_file(root.join("figure.png")).unwrap();
        fs::write(root.join("new.sty"), "new dependency").unwrap();
        assert_eq!(
            fs::read_to_string(revision.root.join("main.tex")).unwrap(),
            "before"
        );
        assert_eq!(
            fs::read(revision.root.join("figure.png")).unwrap(),
            [0, 255, 1, 2]
        );
        assert!(!revision.root.join("new.sty").exists());
        assert!(!revision.root.join(".latexd").exists());
        assert_eq!(
            revision.hashes[Utf8Path::new("main.tex")],
            blake3::hash(b"before").to_hex().to_string()
        );
        let snapshot_root = revision.root.clone();
        drop(revision);
        assert!(!snapshot_root.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unchanged_inputs_are_linked_from_the_previous_snapshot() {
        use std::os::unix::fs::MetadataExt;

        let directory = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(directory.path()).unwrap();
        let build_root = root.join(".latexd/build");
        for (name, text) in [
            ("main.tex", "old"),
            ("figure.eps", "figure"),
            ("a.sty", "a"),
        ] {
            fs::write(root.join(name), text).unwrap();
        }
        let first = Arc::new(ProjectRevision::capture(root, &build_root).await.unwrap());
        let inode = |revision: &ProjectRevision, name: &str| {
            fs::metadata(revision.root.join(name)).unwrap().ino()
        };

        // Fresh files can still change within the resolution of their times.
        let fresh = ProjectRevision::capture_after(root, &build_root, None, Some(first.clone()))
            .await
            .unwrap();
        assert_ne!(inode(&first, "figure.eps"), inode(&fresh, "figure.eps"));

        tokio::time::sleep(STAMP_RESOLUTION * 2).await;
        fs::write(root.join("main.tex"), "new").unwrap();
        // The private copy of this one was damfirst by a compiler.
        fs::write(first.root.join("a.sty"), "damfirst").unwrap();
        let next = ProjectRevision::capture_after(root, &build_root, None, Some(first.clone()))
            .await
            .unwrap();
        assert_eq!(inode(&first, "figure.eps"), inode(&next, "figure.eps"));
        assert_ne!(inode(&first, "main.tex"), inode(&next, "main.tex"));
        assert_eq!(next.sources[Utf8Path::new("main.tex")], "new");
        assert_eq!(fs::read_to_string(next.root.join("a.sty")).unwrap(), "a");
        assert_eq!(
            next.hashes[Utf8Path::new("figure.eps")],
            first.hashes[Utf8Path::new("figure.eps")]
        );
        drop(first);
        assert_eq!(
            fs::read_to_string(next.root.join("figure.eps")).unwrap(),
            "figure"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn snapshot_materializes_linked_inputs_and_rejects_directory_cycles() {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(directory.path()).unwrap();
        fs::write(root.join("main.tex"), "source").unwrap();
        std::os::unix::fs::symlink("main.tex", root.join("linked.tex")).unwrap();
        let revision = ProjectRevision::capture(root, &root.join(".latexd/build"))
            .await
            .unwrap();
        assert!(
            !fs::symlink_metadata(revision.root.join("linked.tex"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        fs::write(root.join("main.tex"), "changed").unwrap();
        assert_eq!(
            fs::read_to_string(revision.root.join("linked.tex")).unwrap(),
            "source"
        );
        std::os::unix::fs::symlink(".", root.join("cycle")).unwrap();
        assert!(
            ProjectRevision::capture(root, &root.join(".latexd/build"))
                .await
                .unwrap_err()
                .to_string()
                .contains("cyclic")
        );
    }
}
