//! Finds TeX input, font and map files in installed `texmf` trees.
//!
//! This follows the search order of a TeX Live installation for `pdflatex`: the
//! project directory first, then each tree, and inside a tree the more specific
//! directories first. Only the `ls-R` index of a tree is read, so a lookup does
//! not walk directories.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use crate::host::{FileKind, Host, HostFile};

/// Directory prefixes inside a tree, in search order. A longer prefix comes first.
fn subtrees(kind: FileKind) -> &'static [&'static str] {
    match kind {
        FileKind::Tex => &["tex/latex/", "tex/generic/", "tex/"],
        FileKind::Tfm => &["fonts/tfm/"],
        FileKind::VirtualFont => &["fonts/vf/"],
        FileKind::Format => &["web2c/pdftex/", "web2c/"],
        FileKind::FontMap => &[
            "fonts/map/pdflatex/",
            "fonts/map/pdftex/",
            "fonts/map/dvips/",
            "fonts/map/",
        ],
        FileKind::Encoding => &["fonts/enc/"],
        FileKind::Type1 => &["fonts/type1/"],
        FileKind::TrueType => &["fonts/truetype/", "fonts/opentype/"],
        FileKind::Bitmap => &["fonts/pk/ljfour/", "fonts/pk/"],
        FileKind::Image => &["tex/latex/", "tex/generic/", "tex/"],
        FileKind::Bst => &["bibtex/bst/"],
        FileKind::Bib => &["bibtex/bib/"],
        FileKind::IndexStyle => &["makeindex/"],
    }
}

/// Ends a walk through links that lead to one of their own parents.
const MAX_TREE_DEPTH: usize = 12;

/// The index of one or more trees.
#[derive(Debug, Default)]
pub struct Texmf {
    roots: Vec<PathBuf>,
    dirs: Vec<(u32, Box<str>)>,
    files: HashMap<Box<str>, Vec<u32>>,
    #[cfg(feature = "opentype")]
    fonts: std::sync::OnceLock<tex_opentype::FontIndex>,
    #[cfg(feature = "opentype")]
    font_dirs: Vec<PathBuf>,
}

impl Texmf {
    /// Indexes the given trees; earlier trees win.
    pub fn open(roots: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut texmf = Self::default();
        for root in roots {
            let index = std::fs::read(root.join("ls-R")).ok();
            let number = texmf.roots.len() as u32;
            match index {
                Some(index) => texmf.add_index(number, &String::from_utf8_lossy(&index)),
                None if root.is_dir() => texmf.add_directory(number, &root),
                None => continue,
            }
            texmf.roots.push(root);
        }
        texmf
    }

    /// Include additional native font directories in name lookups. File
    /// lookup stays confined to the existing project and TeX search paths.
    /// The index is shared by all hosts and built only on the first request.
    #[cfg(feature = "opentype")]
    pub fn with_font_directories(mut self, dirs: impl IntoIterator<Item = PathBuf>) -> Self {
        self.font_dirs.extend(dirs);
        self.fonts.take();
        self
    }

    /// Add the platform's conventional user and system font directories.
    #[cfg(feature = "opentype")]
    pub fn with_system_fonts(self) -> Self {
        self.with_font_directories(system_font_dirs())
    }

    /// Indexes a tree without `ls-R`. The trees of a user usually have none.
    fn add_directory(&mut self, number: u32, root: &Path) {
        let mut waiting = vec![(root.to_owned(), String::new(), 0)];
        while let Some((path, name, depth)) = waiting.pop() {
            let Ok(entries) = std::fs::read_dir(&path) else {
                continue;
            };
            let mut entries: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
            entries.sort();
            let dir = self.dirs.len() as u32;
            self.dirs.push((number, name.clone().into_boxed_str()));
            for entry in entries {
                let Some(base) = entry.file_name().and_then(|base| base.to_str()) else {
                    continue;
                };
                if !entry.is_dir() {
                    self.files.entry(base.into()).or_default().push(dir);
                } else if depth < MAX_TREE_DEPTH && !base.starts_with('.') {
                    waiting.push((entry.clone(), format!("{name}{base}/"), depth + 1));
                }
            }
        }
    }

    fn add_index(&mut self, root: u32, index: &str) {
        let mut dir = None;
        for line in index.lines() {
            if line.is_empty() || line.starts_with('%') {
                continue;
            }
            if let Some(name) = line.strip_suffix(':') {
                let name = name.strip_prefix("./").unwrap_or(name);
                let name = if name.is_empty() || name == "." {
                    String::new()
                } else {
                    format!("{name}/")
                };
                self.dirs.push((root, name.into_boxed_str()));
                dir = Some(self.dirs.len() as u32 - 1);
            } else if let Some(dir) = dir {
                self.files.entry(line.into()).or_default().push(dir);
            }
        }
    }

    /// The trees of the local TeX installation: `TEXMFROOTS` (a path list) when
    /// set, else the usual places of Debian and of TeX Live itself.
    pub fn discover() -> Self {
        if let Some(list) = std::env::var_os("TEXMFROOTS") {
            return Self::open(std::env::split_paths(&list));
        }
        let mut roots = home_trees();
        roots.extend(system_trees());
        Self::open(roots)
    }

    /// Like [`Self::discover`], but without the trees of the user and without
    /// `TEXMFROOTS`: only files that belong to the installation.
    pub fn installed() -> Self {
        Self::open(system_trees())
    }

    /// The files that [`Self::find`] can return for a kind: the name inside of the
    /// tree and the path. The best of several files with one base name is first.
    pub fn list(&self, kind: FileKind) -> Vec<(String, PathBuf)> {
        let mut found = Vec::new();
        for (base, dirs) in &self.files {
            for &dir in dirs {
                if let Some(rank) = self.rank(dir, kind) {
                    found.push((base, rank, dir));
                }
            }
        }
        found.sort();
        found
            .into_iter()
            .map(|(base, _, dir)| {
                let (root, path) = &self.dirs[dir as usize];
                let name = format!("{path}{base}");
                let full = self.roots[*root as usize].join(&name);
                (name, full)
            })
            .collect()
    }

    /// The place of a directory in the search order for a kind.
    fn rank(&self, dir: u32, kind: FileKind) -> Option<(u32, usize, u32)> {
        let (root, path) = &self.dirs[dir as usize];
        let subtree = subtrees(kind)
            .iter()
            .position(|prefix| path.starts_with(prefix))?;
        Some((*root, subtree, dir))
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    /// The path of a file below the trees.
    pub fn find(&self, name: &str, kind: FileKind) -> Option<PathBuf> {
        let (inner, base) = match name.rsplit_once('/') {
            Some((inner, base)) => (format!("/{inner}/"), base),
            None => (String::new(), name),
        };
        let candidates = self.files.get(base)?;
        let (_, _, best) = candidates
            .iter()
            .filter(|&&dir| {
                inner.is_empty() || format!("/{}", self.dirs[dir as usize].1).ends_with(&inner)
            })
            .filter_map(|&dir| self.rank(dir, kind))
            .min()?;
        let (root, path) = &self.dirs[best as usize];
        Some(self.roots[*root as usize].join(&**path).join(base))
    }
}

#[cfg(feature = "opentype")]
fn system_font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let env_path = |var| {
        std::env::var_os(var)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    if cfg!(windows) {
        if let Some(local) = env_path("LOCALAPPDATA") {
            dirs.push(local.join("Microsoft/Windows/Fonts"));
        }
        if let Some(system) = env_path("WINDIR") {
            dirs.push(system.join("Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        if let Some(home) = env_path("HOME") {
            dirs.push(home.join("Library/Fonts"));
        }
        dirs.extend(["/Library/Fonts", "/System/Library/Fonts"].map(PathBuf::from));
    } else {
        let home = env_path("HOME");
        if let Some(data) =
            env_path("XDG_DATA_HOME").or_else(|| home.as_ref().map(|h| h.join(".local/share")))
        {
            dirs.push(data.join("fonts"));
        }
        if let Some(home) = home {
            dirs.push(home.join(".fonts"));
        }
        let data = std::env::var_os("XDG_DATA_DIRS")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        dirs.extend(
            std::env::split_paths(&data)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("fonts")),
        );
    }
    dirs
}

/// The usual places of Debian and of TeX Live itself.
fn system_trees() -> Vec<PathBuf> {
    let mut roots = [
        "/usr/local/share/texmf",
        "/etc/texmf",
        "/var/lib/texmf",
        "/usr/share/texmf",
        "/usr/share/texlive/texmf-dist",
        "/usr/share/texmf-dist",
    ]
    .map(PathBuf::from)
    .to_vec();
    if let Ok(years) = std::fs::read_dir("/usr/local/texlive") {
        let mut years: Vec<_> = years.flatten().map(|year| year.path()).collect();
        years.sort();
        if let Some(year) = years
            .iter()
            .rev()
            .find(|year| year.join("texmf-dist").is_dir())
        {
            for tree in ["texmf-config", "texmf-var", "texmf-dist"] {
                roots.push(year.join(tree));
            }
        }
    }
    roots
}

/// The trees in the home directory: that for files of the user, and those of the
/// newest TeX Live, which hold bitmap fonts and font maps made for this user.
fn home_trees() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let mut trees = Vec::new();
    let mut years: Vec<PathBuf> = std::fs::read_dir(&home)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(".texlive"))
        })
        .collect();
    years.sort();
    if let Some(year) = years.pop() {
        trees.extend([year.join("texmf-config"), year.join("texmf-var")]);
    }
    trees.extend([home.join("texmf"), home.join("Library/texmf")]);
    trees
}

/// The project directory of a host. A clone can change it between two runs.
#[derive(Debug, Clone, Default)]
pub struct ProjectRoot(Arc<Mutex<PathBuf>>);

impl ProjectRoot {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self(Arc::new(Mutex::new(root.into())))
    }

    pub fn set(&self, root: impl Into<PathBuf>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = root.into();
    }

    pub fn get(&self) -> PathBuf {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Contents of a file in a tree with the time and length it had.
type Cached = (Option<SystemTime>, u64, Arc<[u8]>);

/// Reads files of a project directory and of the installed trees.
pub struct NativeHost {
    root: ProjectRoot,
    texmf: Arc<Texmf>,
    /// Files of the trees that were read already. A session asks for all of them
    /// again before each run.
    cache: HashMap<PathBuf, Cached>,
    /// Contents that replace files on disk, such as unsaved editor buffers.
    overlay: HashMap<String, Arc<[u8]>>,
    /// Bitmap fonts that `mktexpk` was asked for.
    made: HashMap<String, Option<PathBuf>>,
    stop: Arc<AtomicBool>,
}

impl NativeHost {
    pub fn new(root: impl Into<PathBuf>, texmf: Arc<Texmf>) -> Self {
        Self::with_root(ProjectRoot::new(root), texmf)
    }

    pub fn with_root(root: ProjectRoot, texmf: Arc<Texmf>) -> Self {
        Self {
            root,
            texmf,
            cache: HashMap::new(),
            overlay: HashMap::new(),
            made: HashMap::new(),
            stop: Arc::default(),
        }
    }

    /// A run ends soon after `stop` becomes true. The owner sets it back.
    pub fn with_stop(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = stop;
        self
    }

    pub fn with_overlay(mut self, overlay: HashMap<String, Arc<[u8]>>) -> Self {
        self.overlay = overlay;
        self
    }

    /// Makes a bitmap font with the program that pdfTeX uses. A resolution of its own
    /// for each size stands in the name; the printer has 600 pixels per inch.
    fn make_bitmap(&mut self, name: &str) -> Option<PathBuf> {
        if let Some(path) = self.made.get(name) {
            return path.clone();
        }
        let path = run_mktexpk(name).filter(|path| path.is_file());
        self.made.insert(name.to_owned(), path.clone());
        path
    }

    /// Names in the overlay have no `./` prefix.
    fn normalized(name: &str) -> &str {
        let mut name = name;
        while let Some(rest) = name.strip_prefix("./") {
            name = rest;
        }
        name
    }

    fn read_cached(&mut self, path: PathBuf) -> Option<Arc<[u8]>> {
        let meta = std::fs::metadata(&path).ok()?;
        let stamp = (meta.modified().ok(), meta.len());
        if let Some((time, length, data)) = self.cache.get(&path)
            && (*time, *length) == stamp
        {
            return Some(data.clone());
        }
        let data: Arc<[u8]> = std::fs::read(&path).ok()?.into();
        self.cache.insert(path, (stamp.0, stamp.1, data.clone()));
        Some(data)
    }

    fn locate(&self, name: &str, kind: FileKind) -> Option<PathBuf> {
        let local = self.root.get().join(name);
        if local.is_file() {
            return Some(local);
        }
        if Path::new(name).is_absolute() {
            return None;
        }
        self.texmf
            .find(name, kind)
            .filter(|path| path.is_file())
            .or_else(|| same_name_in_other_case(&local))
    }
}

fn run_mktexpk(name: &str) -> Option<PathBuf> {
    const PRINTER: u32 = 600;
    let (font, resolution) = name.strip_suffix("pk")?.rsplit_once('.')?;
    let resolution: u32 = resolution.parse().ok()?;
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'+');
    if font.starts_with('-') || !font.bytes().all(plain) {
        return None;
    }
    let output = std::process::Command::new("mktexpk")
        .args(["--mfmode", "/", "--bdpi", &PRINTER.to_string(), "--mag"])
        .arg(format!(
            "{}+{}/{PRINTER}",
            resolution / PRINTER,
            resolution % PRINTER
        ))
        .args(["--dpi", &resolution.to_string(), font])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let path = String::from_utf8(output.stdout).ok()?;
    let path = path.lines().last()?.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Projects from systems that ignore the case of file names often have `ACL.sty`
/// in the source and `acl.sty` on disk. TeX Live accepts this as well, but only
/// for files outside of its trees.
fn same_name_in_other_case(path: &Path) -> Option<PathBuf> {
    let (directory, name) = (path.parent()?, path.file_name()?.to_str()?);
    let mut found: Vec<PathBuf> = std::fs::read_dir(directory)
        .ok()?
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|other| other.eq_ignore_ascii_case(name))
        })
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    found.sort();
    found.into_iter().next()
}

impl Host for NativeHost {
    #[cfg(feature = "opentype")]
    fn find_font(
        &mut self,
        place: &tex_opentype::FontPlace,
        size: i32,
    ) -> Option<tex_opentype::FoundFont> {
        let index = self.texmf.fonts.get_or_init(|| {
            let mut index = tex_opentype::FontIndex::default();
            for (_, path) in self.texmf.list(FileKind::TrueType) {
                if let (Some(name), Ok(file)) = (path.to_str(), std::fs::File::open(&path)) {
                    let _ = index.add_from(name, file);
                }
            }
            for directory in &self.texmf.font_dirs {
                index.add_directory(directory);
            }
            index
        });
        index.find_place(place, size)
    }

    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        let plain = Self::normalized(name);
        if let Some(data) = self.overlay.get(plain) {
            return Some(HostFile {
                path: plain.into(),
                data: data.clone(),
            });
        }
        if name == "/dev/null" {
            // Packages open this file to find out which system they run on.
            return Some(HostFile {
                path: name.into(),
                data: Arc::from([]),
            });
        }
        let mut path = self.locate(name, kind);
        if path.is_none() && kind == FileKind::Bitmap {
            path = self.make_bitmap(name);
        }
        let path = path?;
        if let Ok(inside) = path.strip_prefix(self.root.get()) {
            return Some(HostFile {
                path: Self::normalized(&inside.to_string_lossy()).into(),
                data: std::fs::read(&path).ok()?.into(),
            });
        }
        Some(HostFile {
            path: path.to_string_lossy().into(),
            data: self.read_cached(path)?,
        })
    }

    fn modified(&mut self, name: &str) -> Option<i64> {
        let path = self.locate(name, FileKind::Tex)?;
        let time = std::fs::metadata(path).ok()?.modified().ok()?;
        let since = time.duration_since(std::time::UNIX_EPOCH).ok()?;
        i64::try_from(since.as_secs()).ok()
    }

    fn cancelled(&mut self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Texmf {
        let mut texmf = Texmf {
            roots: vec!["/a".into(), "/b".into()],
            ..Texmf::default()
        };
        texmf.add_index(
            0,
            "% ls-R\n./:\ntex\n\n./tex/plain/base:\nplain.tex\nx.sty\n\n./fonts/tfm/public/cm:\ncmr10.tfm\n",
        );
        texmf.add_index(
            1,
            "./tex/latex/base:\narticle.cls\nx.sty\n\n./tex/generic/x:\nx.sty\nplain.tex\n",
        );
        texmf
    }

    #[test]
    fn a_project_file_is_found_in_another_case_after_the_trees() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("acl2023.sty"), "x").unwrap();
        let mut host = NativeHost::new(dir.path(), Arc::new(Texmf::default()));
        let requested = dir.path().join("ACL2023.sty");
        // A case-insensitive filesystem satisfies the exact lookup before
        // the directory search. Exercise the fallback on both kinds of volume.
        assert_eq!(
            same_name_in_other_case(&requested),
            Some(dir.path().join("acl2023.sty"))
        );
        let expected = if requested.is_file() {
            "ACL2023.sty"
        } else {
            "acl2023.sty"
        };
        let file = host.read("ACL2023.sty", FileKind::Tex).unwrap();
        assert_eq!((&*file.path, &*file.data), (expected, &b"x"[..]));
        assert!(host.read("ACL2024.sty", FileKind::Tex).is_none());
        assert!(host.read("/dev/null", FileKind::Tex).is_some());
    }

    #[test]
    fn the_first_tree_wins_and_then_the_more_specific_directory() {
        let texmf = sample();
        let find = |name| texmf.find(name, FileKind::Tex);
        assert_eq!(
            find("x.sty").as_deref(),
            Some(Path::new("/a/tex/plain/base/x.sty"))
        );
        assert_eq!(
            find("article.cls").as_deref(),
            Some(Path::new("/b/tex/latex/base/article.cls"))
        );
        assert_eq!(
            find("base/article.cls").as_deref(),
            Some(Path::new("/b/tex/latex/base/article.cls"))
        );
        assert_eq!(find("other/article.cls"), None);
        assert_eq!(find("cmr10.tfm"), None);
        assert!(texmf.find("cmr10.tfm", FileKind::Tfm).is_some());

        let listed = texmf.list(FileKind::Tex);
        let named = |base: &str| -> Vec<&str> {
            let names = listed.iter().map(|(name, _)| name.as_str());
            names.filter(|name| name.ends_with(base)).collect()
        };
        assert_eq!(
            named("/x.sty"),
            [
                "tex/plain/base/x.sty",
                "tex/latex/base/x.sty",
                "tex/generic/x/x.sty"
            ]
        );
        assert_eq!(texmf.list(FileKind::Tfm).len(), 1);
    }
}
