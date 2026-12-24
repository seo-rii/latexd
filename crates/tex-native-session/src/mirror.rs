//! The private working directory shared by every engine run of one document.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    sync::Arc,
};

use anyhow::{Context, Result};
use camino::{Utf8Path, Utf8PathBuf};

use crate::platform;

/// Text larger than this is compared as a whole instead of by prefix.
const MAX_PREFIX_BYTES: usize = 16 * 1024 * 1024;

/// One project input to be reflected into the mirror.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: Utf8PathBuf,
    pub source: Utf8PathBuf,
    /// Content hash if the caller already knows it.
    pub hash: Option<blake3::Hash>,
}

/// The content of a mirrored file at one point in time.
#[derive(Debug, Clone)]
pub struct FileVersion {
    pub hash: blake3::Hash,
    pub bytes: Option<Arc<[u8]>>,
}

/// The figure from which epstopdf has made `path`. It can be in another folder.
pub fn source_of_figure(path: &Utf8Path, files: &FileMap) -> Option<Utf8PathBuf> {
    let (name, extension) = path
        .as_str()
        .strip_suffix("-converted-to.pdf")?
        .rsplit_once('-')?;
    let source = Utf8PathBuf::from(format!("{name}.{extension}"));
    if files.contains_key(&source) {
        return Some(source);
    }
    let same_name = |known: &&Utf8PathBuf| known.file_name() == source.file_name();
    files.keys().find(same_name).cloned()
}

/// The files that a document holds in `filecontents` environments, with their text. LaTeX writes
/// them only if they do not exist.
fn files_in_document(text: &[u8]) -> BTreeMap<&str, &[u8]> {
    let find = |from: usize, words: &[u8]| {
        let mut places = text[from..].windows(words.len());
        places.position(|part| part == words).map(|at| from + at)
    };
    let mut files = BTreeMap::new();
    let mut position = 0;
    while let Some(begin) = find(position, b"\\begin{filecontents") {
        position = begin + 1;
        let Some(start) = find(begin, b"}") else {
            break;
        };
        // An option can stand before the name.
        let (Some(open), Some(end)) = (find(start, b"{"), find(start, b"\\end{filecontents"))
        else {
            continue;
        };
        let Some(close) = find(open, b"}").filter(|close| *close < end) else {
            continue;
        };
        if let Ok(name) = std::str::from_utf8(&text[open + 1..close]) {
            files.insert(name.trim(), &text[close..end]);
        }
        position = end;
    }
    files
}

impl PartialEq for FileVersion {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash
    }
}

impl FileVersion {
    pub(crate) fn new(bytes: Vec<u8>) -> Self {
        Self {
            hash: blake3::hash(&bytes),
            bytes: (bytes.len() <= MAX_PREFIX_BYTES && !bytes.contains(&0)).then(|| bytes.into()),
        }
    }

    /// Whether a reader that consumed `consumed` bytes could tell them apart.
    pub fn shares_prefix(&self, other: &Self, consumed: usize) -> bool {
        self.hash == other.hash
            || match (&self.bytes, &other.bytes) {
                (Some(left), Some(right)) => {
                    left.len() >= consumed
                        && right.len() >= consumed
                        && left[..consumed] == right[..consumed]
                }
                _ => false,
            }
    }

    /// End of the range in `other` that differs from this version.
    pub fn last_difference(&self, other: &Self) -> Option<usize> {
        let (left, right) = (self.bytes.as_ref()?, other.bytes.as_ref()?);
        let start = self.first_difference(other)?;
        let shared = left[start..]
            .iter()
            .rev()
            .zip(right[start..].iter().rev())
            .take_while(|(left, right)| left == right)
            .count();
        Some(right.len() - shared)
    }

    /// Offset of the first byte that differs.
    pub fn first_difference(&self, other: &Self) -> Option<usize> {
        let (left, right) = (self.bytes.as_ref()?, other.bytes.as_ref()?);
        (self.hash != other.hash).then(|| {
            left.iter()
                .zip(right.iter())
                .position(|(left, right)| left != right)
                .unwrap_or_else(|| left.len().min(right.len()))
        })
    }
}

pub type FileMap = BTreeMap<Utf8PathBuf, FileVersion>;

#[derive(Debug)]
pub struct Mirror {
    root: Utf8PathBuf,
    files: Arc<FileMap>,
    /// Last project version of each input, independent of engine overwrites.
    project: FileMap,
    generated: BTreeSet<Utf8PathBuf>,
}

impl Mirror {
    /// Creates an empty mirror. An existing directory is replaced, because its
    /// contents cannot be attributed to a known revision.
    pub fn create(root: &Utf8Path) -> Result<Self> {
        if root.exists() {
            fs::remove_dir_all(root)
                .with_context(|| format!("failed to reset engine workspace {root}"))?;
        }
        fs::create_dir_all(root)
            .with_context(|| format!("failed to create engine workspace {root}"))?;
        let root = Utf8PathBuf::from_path_buf(fs::canonicalize(root)?)
            .map_err(|_| anyhow::anyhow!("engine workspace path is not UTF-8"))?;
        Ok(Self {
            root: platform::plain(root),
            files: Arc::default(),
            project: BTreeMap::new(),
            generated: BTreeSet::new(),
        })
    }

    pub fn root(&self) -> &Utf8Path {
        &self.root
    }

    /// A consistent view of everything a run started now can read.
    pub fn files(&self) -> &Arc<FileMap> {
        &self.files
    }

    /// Reflects the project and returns the paths whose content changed. An
    /// engine output that replaced a project file is kept until the project's
    /// own version of that file changes.
    pub fn sync(&mut self, sources: &[SourceFile]) -> Result<BTreeSet<Utf8PathBuf>> {
        let is_first = self.project.is_empty();
        let (mut changed, mut edited) = (BTreeSet::new(), BTreeSet::new());
        let mut replaced = Vec::new();
        let current = sources
            .iter()
            .map(|source| source.path.clone())
            .collect::<BTreeSet<_>>();
        let deleted = self
            .project
            .keys()
            .filter(|path| !current.contains(*path))
            .cloned()
            .collect::<Vec<_>>();
        for path in deleted {
            replaced.extend(self.project.remove(&path).map(|earlier| (earlier, None)));
            if !self.generated.contains(&path) {
                self.delete(&path)?;
                changed.insert(path);
            }
        }
        for source in sources {
            if let (Some(hash), Some(known)) = (source.hash, self.project.get(&source.path))
                && known.hash == hash
            {
                continue;
            }
            let bytes = fs::read(&source.source)
                .with_context(|| format!("failed to read project input {}", source.source))?;
            let hash = blake3::hash(&bytes);
            if self
                .project
                .get(&source.path)
                .is_some_and(|known| known.hash == hash)
            {
                continue;
            }
            let mirrored = self
                .files
                .get(&source.path)
                .is_some_and(|known| known.hash == hash);
            if !mirrored {
                let modified = is_first
                    .then(|| fs::metadata(&source.source)?.modified())
                    .transpose()?;
                self.store(&source.path, |target| {
                    // Not a second read, which could see a later save.
                    fs::write(target, &bytes)?;
                    // Programs compare the dates of a figure and of what was made from it. What
                    // comes later is newer, whatever its own date is.
                    if let Some(modified) = modified {
                        let copy = fs::File::options().write(true).open(target)?;
                        copy.set_modified(modified)?;
                    }
                    Ok(())
                })?;
            }
            let version = FileVersion::new(bytes);
            if let Some(earlier) = self.project.insert(source.path.clone(), version.clone()) {
                edited.insert(source.path.clone());
                replaced.push((earlier, Some(version.clone())));
            }
            self.generated.remove(&source.path);
            if mirrored {
                continue;
            }
            Arc::make_mut(&mut self.files).insert(source.path.clone(), version);
            changed.insert(source.path.clone());
        }
        let mut names = BTreeSet::new();
        for (earlier, later) in &replaced {
            let text = |version: &Option<Arc<[u8]>>| version.clone().unwrap_or_default();
            let earlier = text(&earlier.bytes);
            let later = text(&later.as_ref().and_then(|later| later.bytes.clone()));
            let later = files_in_document(&later);
            for (name, text) in files_in_document(&earlier) {
                if later.get(name) != Some(&text) {
                    names.insert(name.to_owned());
                    names.insert(format!("{name}.tex"));
                }
            }
        }
        // Dates do not tell apart what happens within a second.
        let outdated = self.files.keys().filter(|path| {
            let from_document = self.generated.contains(*path)
                && !self.project.contains_key(*path)
                && names.iter().any(|name| path.ends_with(name));
            !changed.contains(*path)
                && (from_document
                    || source_of_figure(path, &self.files)
                        .is_some_and(|source| edited.contains(&source)))
        });
        for path in outdated.cloned().collect::<Vec<_>>() {
            self.generated.remove(&path);
            self.delete(&path)?;
            changed.insert(path);
        }
        Ok(changed)
    }

    /// The project's own version of each input.
    pub fn project(&self) -> &FileMap {
        &self.project
    }

    /// The current version of each file that the engine or a tool wrote.
    pub fn generated(&self) -> FileMap {
        self.generated
            .iter()
            .filter_map(|path| Some((path.clone(), self.files.get(path)?.clone())))
            .collect()
    }

    /// Brings back an earlier set of written files, and returns the paths that
    /// changed. Nothing happens if the content of one of them was not kept.
    pub fn restore_generated(
        &mut self,
        earlier: &FileMap,
    ) -> Result<Option<BTreeSet<Utf8PathBuf>>> {
        let changed = earlier
            .iter()
            .filter(|(path, version)| self.files.get(*path) != Some(version))
            .map(|(path, version)| (path.clone(), version.clone()))
            .collect::<Vec<_>>();
        if changed.iter().any(|(_, version)| version.bytes.is_none()) {
            return Ok(None);
        }
        let mut paths = self.retain_generated(&earlier.keys().cloned().collect())?;
        for (path, version) in changed {
            self.write(&path, version)?;
            paths.insert(path);
        }
        self.generated.extend(earlier.keys().cloned());
        Ok(Some(paths))
    }

    /// Undoes what a run has written that was stopped before its end.
    pub fn repair(&mut self, untracked: impl Fn(&Utf8Path) -> bool) -> Result<()> {
        let mut damaged = Vec::new();
        for (path, version) in self.files.iter() {
            // Engines only write text, apart from the outputs that are not tracked.
            if let Some(bytes) = &version.bytes
                && fs::read(self.root.join(path)).ok().as_deref() != Some(bytes)
            {
                damaged.push((path.clone(), bytes.clone()));
            }
        }
        for (path, bytes) in damaged {
            self.store(&path, |target| fs::write(target, &bytes))?;
        }
        for path in self.all_files()? {
            if !self.files.contains_key(&path) && !untracked(&path) {
                fs::remove_file(self.root.join(path))?;
            }
        }
        Ok(())
    }

    /// The files that are not what this mirror knows, because a command of the document has written
    /// them. The project's own are only compared if TeX has `read` them.
    pub fn changed_files(&self, read: &BTreeSet<Utf8PathBuf>) -> Result<BTreeSet<Utf8PathBuf>> {
        let mut changed = self.generated.clone();
        for path in self.all_files()? {
            let own = self.project.contains_key(&path) && !self.generated.contains(&path);
            let same = own && !read.contains(&path)
                || self.files.get(&path).is_some_and(|version| {
                    fs::read(self.root.join(&path))
                        .is_ok_and(|bytes| blake3::hash(&bytes) == version.hash)
                });
            if same {
                changed.remove(&path);
            } else {
                changed.insert(path);
            }
        }
        Ok(changed)
    }

    fn all_files(&self) -> Result<Vec<Utf8PathBuf>> {
        let mut files = Vec::new();
        let mut directories = vec![Utf8PathBuf::new()];
        while let Some(directory) = directories.pop() {
            for entry in self.root.join(&directory).read_dir_utf8()? {
                let entry = entry?;
                let path = directory.join(entry.file_name());
                if entry.file_type()?.is_dir() {
                    directories.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        Ok(files)
    }

    /// Copies a file that is not tracked, such as a finished PDF, into place.
    pub fn place(&self, path: &Utf8Path, source: &Utf8Path) -> Result<()> {
        self.store(path, |target| fs::copy(source, target).map(|_| ()))
    }

    pub fn has_project_file(&self, path: &Utf8Path) -> bool {
        self.project.contains_key(path)
    }

    /// Records files written by the engine or a helper tool.
    pub fn absorb<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a Utf8Path>,
    ) -> Result<BTreeSet<Utf8PathBuf>> {
        let mut changed = BTreeSet::new();
        for path in paths {
            let version = match fs::read(self.root.join(path)) {
                Ok(bytes) => Some(FileVersion::new(bytes)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("failed to read engine file {path}"));
                }
            };
            if self.files.get(path) != version.as_ref() {
                changed.insert(path.to_owned());
            }
            match version {
                Some(version) => {
                    self.generated.insert(path.to_owned());
                    Arc::make_mut(&mut self.files).insert(path.to_owned(), version);
                }
                None => {
                    self.generated.remove(path);
                    Arc::make_mut(&mut self.files).remove(path);
                }
            }
        }
        Ok(changed)
    }

    /// Drops outputs of earlier runs that the current document no longer
    /// produces, restoring any project file they had replaced.
    pub fn retain_generated(
        &mut self,
        keep: &BTreeSet<Utf8PathBuf>,
    ) -> Result<BTreeSet<Utf8PathBuf>> {
        let stale = self
            .generated
            .iter()
            .filter(|path| !keep.contains(*path))
            .cloned()
            .collect::<BTreeSet<_>>();
        for path in &stale {
            self.discard(path)?;
        }
        Ok(stale)
    }

    fn discard(&mut self, path: &Utf8Path) -> Result<()> {
        self.generated.remove(path);
        match self.project.get(path).cloned() {
            Some(version) if version.bytes.is_some() => self.write(path, version),
            _ => self.delete(path),
        }
    }

    /// Replaces a generated file with a known earlier version.
    pub fn restore(&mut self, path: &Utf8Path, version: Option<FileVersion>) -> Result<()> {
        match version {
            Some(version) if version.bytes.is_some() => self.write(path, version),
            _ => self.discard(path),
        }
    }

    fn write(&mut self, path: &Utf8Path, version: FileVersion) -> Result<()> {
        let bytes = version.bytes.clone().unwrap_or_default();
        self.store(path, |target| fs::write(target, &bytes))?;
        Arc::make_mut(&mut self.files).insert(path.to_owned(), version);
        Ok(())
    }

    fn delete(&mut self, path: &Utf8Path) -> Result<()> {
        match fs::remove_file(self.root.join(path)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("failed to remove mirrored {path}"));
            }
        }
        Arc::make_mut(&mut self.files).remove(path);
        Ok(())
    }

    /// Checkpoints can hold descriptors of the replaced file, so its inode must
    /// never be modified in place.
    fn store(
        &self,
        path: &Utf8Path,
        write: impl FnOnce(&Utf8Path) -> io::Result<()>,
    ) -> Result<()> {
        let target = self.root.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = Utf8PathBuf::from(format!("{target}.latexd-new"));
        write(&temporary)
            .and_then(|()| fs::rename(&temporary, &target))
            .with_context(|| format!("failed to mirror {path}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(root: &Utf8Path, path: &str, text: &str) -> SourceFile {
        fs::write(root.join(path), text).unwrap();
        SourceFile {
            path: path.into(),
            source: root.join(path),
            hash: None,
        }
    }

    #[test]
    fn an_edited_figure_is_converted_again() {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(directory.path()).unwrap();
        let mut mirror = Mirror::create(&root.join("mirror")).unwrap();
        fs::create_dir(root.join("figures")).unwrap();
        let shipped = source(root, "figures/b-eps-converted-to.pdf", "B");
        let figures = |a: &str, b: &str| {
            let figures = [("figures/a.eps", a), ("figures/b.eps", b)];
            let figures = figures.map(|(path, text)| source(root, path, text));
            [figures.to_vec(), vec![shipped.clone()]].concat()
        };
        mirror.sync(&figures("1", "1")).unwrap();
        let modified = |path: &Utf8Path| fs::metadata(path).unwrap().modified().unwrap();
        let copy = mirror.root().join(&shipped.path);
        assert_eq!(modified(&copy), modified(&shipped.source));

        let converted = Utf8Path::new("converted/a-eps-converted-to.pdf");
        fs::create_dir(mirror.root().join("converted")).unwrap();
        fs::write(mirror.root().join(converted), "A").unwrap();
        mirror.absorb([converted]).unwrap();
        let changed = mirror.sync(&figures("2", "1")).unwrap();
        assert_eq!(
            changed,
            ["converted/a-eps-converted-to.pdf", "figures/a.eps"]
                .map(Into::into)
                .into()
        );
        assert!(!mirror.root().join(converted).exists() && copy.exists());

        mirror.sync(&figures("2", "2")).unwrap();
        assert!(!copy.exists());
    }

    #[test]
    fn an_edited_file_in_a_document_is_written_again() {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(directory.path()).unwrap();
        let mut mirror = Mirror::create(&root.join("mirror")).unwrap();
        let document = |refs: &str, rest: &str| {
            let text = format!(
                "\\begin{{filecontents}}[noheader]{{refs.bib}}\n{refs}\\end{{filecontents}}\n\
                 \\begin{{filecontents*}}{{part}}\nPart\n\\end{{filecontents*}}\n{rest}"
            );
            [source(root, "main.tex", &text)]
        };
        let mut sync = |sources: &[SourceFile]| {
            let changed = mirror.sync(sources).unwrap();
            let written = ["refs.bib", "part.tex", "main.aux"].map(Utf8Path::new);
            for path in written {
                fs::write(mirror.root().join(path), "written").unwrap();
            }
            mirror.absorb(written).unwrap();
            changed.into_iter().map(String::from).collect::<Vec<_>>()
        };
        assert_eq!(sync(&document("One\n", "Text")), ["main.tex"]);
        assert_eq!(sync(&document("One\n", "More text")), ["main.tex"]);
        assert_eq!(
            sync(&document("Two\n", "More text")),
            ["main.tex", "refs.bib"]
        );
        let without = [source(root, "main.tex", "Text")];
        assert_eq!(sync(&without), ["main.tex", "part.tex", "refs.bib"]);
    }

    #[test]
    fn stopped_runs_leave_nothing_behind() {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(directory.path().join("work")).unwrap();
        let mut mirror = Mirror::create(&root).unwrap();
        fs::write(root.join("main.aux"), "whole").unwrap();
        mirror.absorb([Utf8Path::new("main.aux")]).unwrap();
        fs::create_dir(root.join("parts")).unwrap();
        for path in ["main.aux", "main.toc", "main.log", "parts/one.aux"] {
            fs::write(root.join(path), "half").unwrap();
        }
        mirror.repair(|path| path == "main.log").unwrap();
        assert_eq!(fs::read(root.join("main.aux")).unwrap(), b"whole");
        assert!(root.join("main.log").exists());
        assert!(!root.join("main.toc").exists() && !root.join("parts/one.aux").exists());
    }

    #[test]
    fn earlier_outputs_come_back() {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(directory.path().join("work")).unwrap();
        let mut mirror = Mirror::create(&root).unwrap();
        let write = |mirror: &mut Mirror, path: &str, bytes: &[u8]| {
            fs::write(root.join(path), bytes).unwrap();
            mirror.absorb([Utf8Path::new(path)]).unwrap();
        };
        write(&mut mirror, "main.aux", b"first");
        write(&mut mirror, "same.toc", b"same");
        let earlier = mirror.generated();
        write(&mut mirror, "main.aux", b"second");
        write(&mut mirror, "new.out", b"new");
        let later = mirror.generated();

        let changed = mirror.restore_generated(&earlier).unwrap().unwrap();
        assert_eq!(
            changed,
            BTreeSet::from(["main.aux".into(), "new.out".into()])
        );
        assert_eq!(mirror.generated(), earlier);
        assert_eq!(fs::read(root.join("main.aux")).unwrap(), b"first");
        assert!(!root.join("new.out").exists());

        mirror.restore_generated(&later).unwrap().unwrap();
        assert_eq!(fs::read(root.join("new.out")).unwrap(), b"new");

        // Binary files are not kept in memory, so nothing can be brought back.
        write(&mut mirror, "figure.pdf", b"\0binary");
        let binary = mirror.generated();
        write(&mut mirror, "figure.pdf", b"\0other");
        write(&mut mirror, "main.aux", b"third");
        assert!(mirror.restore_generated(&binary).unwrap().is_none());
        assert_eq!(fs::read(root.join("main.aux")).unwrap(), b"third");
    }

    #[test]
    fn generated_files_survive_until_their_project_version_changes() {
        let directory = tempfile::tempdir().unwrap();
        let base = Utf8Path::from_path(directory.path()).unwrap();
        let project = base.join("project");
        fs::create_dir(&project).unwrap();
        let mut mirror = Mirror::create(&base.join("mirror")).unwrap();
        let sources = [
            source(&project, "main.tex", "one"),
            source(&project, "main.bbl", "shipped"),
        ];
        assert_eq!(mirror.sync(&sources).unwrap().len(), 2);

        fs::write(mirror.root().join("main.bbl"), "generated").unwrap();
        mirror.absorb([Utf8Path::new("main.bbl")]).unwrap();
        assert!(mirror.sync(&sources).unwrap().is_empty());
        let read = |mirror: &Mirror| fs::read_to_string(mirror.root().join("main.bbl")).unwrap();
        assert_eq!(read(&mirror), "generated");

        mirror.retain_generated(&BTreeSet::new()).unwrap();
        assert_eq!(read(&mirror), "shipped");

        let changed = mirror
            .sync(&[source(&project, "main.bbl", "edited")])
            .unwrap();
        assert_eq!(changed.len(), 2, "one edit and one deletion");
        assert_eq!(read(&mirror), "edited");
        assert!(!mirror.root().join("main.tex").exists());
    }

    #[test]
    fn prefixes_are_compared_up_to_the_consumed_length() {
        let old = FileVersion::new(b"same\nold tail".to_vec());
        let new = FileVersion::new(b"same\nnew".to_vec());
        assert!(old.shares_prefix(&new, 5));
        assert!(!old.shares_prefix(&new, 6));
        assert!(!old.shares_prefix(&new, 12), "a shorter file cannot match");
        assert_eq!(old.first_difference(&new), Some(5));
        let binary = FileVersion::new(b"same\0".to_vec());
        assert!(!binary.shares_prefix(&old, 1), "binary data has no prefix");
    }
}
