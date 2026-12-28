//! Finds TeX input, font and map files in installed `texmf` trees.
//!
//! This follows the search order of a TeX Live installation for `pdflatex`: the
//! project directory first, then each tree, and inside a tree the more specific
//! directories first. Only the `ls-R` index of a tree is read, so a lookup does
//! not walk directories.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
        FileKind::Image => &["tex/latex/", "tex/generic/", "tex/"],
    }
}

/// The index of one or more trees.
#[derive(Debug, Default)]
pub struct Texmf {
    roots: Vec<PathBuf>,
    dirs: Vec<(u32, Box<str>)>,
    files: HashMap<Box<str>, Vec<u32>>,
}

impl Texmf {
    /// Indexes the given trees; earlier trees win.
    pub fn open(roots: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut texmf = Self::default();
        for root in roots {
            let Ok(index) = std::fs::read(root.join("ls-R")) else {
                continue;
            };
            let number = texmf.roots.len() as u32;
            texmf.roots.push(root);
            texmf.add_index(number, &String::from_utf8_lossy(&index));
        }
        texmf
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
        let mut roots: Vec<PathBuf> = [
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
        Self::open(roots)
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
        let mut best: Option<((u32, usize, usize), u32)> = None;
        for &dir in candidates {
            let (root, path) = &self.dirs[dir as usize];
            if !inner.is_empty() && !format!("/{path}").ends_with(&inner) {
                continue;
            }
            let Some(rank) = subtrees(kind)
                .iter()
                .position(|prefix| path.starts_with(prefix))
            else {
                continue;
            };
            let key = (*root, rank, dir as usize);
            if best.is_none_or(|(old, _)| key < old) {
                best = Some((key, dir));
            }
        }
        let (root, path) = &self.dirs[best?.1 as usize];
        Some(self.roots[*root as usize].join(&**path).join(base))
    }
}

/// Reads files of a project directory and of the installed trees.
pub struct NativeHost {
    root: PathBuf,
    texmf: Arc<Texmf>,
    /// Contents that replace files on disk, such as unsaved editor buffers.
    overlay: HashMap<String, Arc<[u8]>>,
}

impl NativeHost {
    pub fn new(root: impl Into<PathBuf>, texmf: Arc<Texmf>) -> Self {
        Self {
            root: root.into(),
            texmf,
            overlay: HashMap::new(),
        }
    }

    pub fn with_overlay(mut self, overlay: HashMap<String, Arc<[u8]>>) -> Self {
        self.overlay = overlay;
        self
    }

    /// Names in the overlay have no `./` prefix.
    fn normalized(name: &str) -> &str {
        let mut name = name;
        while let Some(rest) = name.strip_prefix("./") {
            name = rest;
        }
        name
    }

    fn locate(&self, name: &str, kind: FileKind) -> Option<PathBuf> {
        let local = self.root.join(name);
        if local.is_file() {
            return Some(local);
        }
        if Path::new(name).is_absolute() {
            return None;
        }
        self.texmf.find(name, kind).filter(|path| path.is_file())
    }
}

impl Host for NativeHost {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        let plain = Self::normalized(name);
        if let Some(data) = self.overlay.get(plain) {
            return Some(HostFile {
                path: plain.into(),
                data: data.clone(),
            });
        }
        let path = self.locate(name, kind)?;
        let data = std::fs::read(&path).ok()?;
        let shown = match path.strip_prefix(&self.root) {
            Ok(inside) => Self::normalized(&inside.to_string_lossy()).into(),
            Err(_) => path.to_string_lossy().into(),
        };
        Some(HostFile {
            path: shown,
            data: data.into(),
        })
    }

    fn modified(&mut self, name: &str) -> Option<i64> {
        let path = self.locate(name, FileKind::Tex)?;
        let time = std::fs::metadata(path).ok()?.modified().ok()?;
        let since = time.duration_since(std::time::UNIX_EPOCH).ok()?;
        i64::try_from(since.as_secs()).ok()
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
    fn the_first_tree_wins_and_then_the_more_specific_directory() {
        let texmf = sample();
        let find = |name| {
            texmf
                .find(name, FileKind::Tex)
                .map(|p| p.display().to_string())
        };
        assert_eq!(find("x.sty").as_deref(), Some("/a/tex/plain/base/x.sty"));
        assert_eq!(
            find("article.cls").as_deref(),
            Some("/b/tex/latex/base/article.cls")
        );
        assert_eq!(
            find("base/article.cls").as_deref(),
            Some("/b/tex/latex/base/article.cls")
        );
        assert_eq!(find("other/article.cls"), None);
        assert_eq!(find("cmr10.tfm"), None);
        assert!(texmf.find("cmr10.tfm", FileKind::Tfm).is_some());
    }
}
