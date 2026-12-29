//! The files that a document can read: first those of the project, then the TeX
//! files that the surrounding program finds.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tex_engine::md5::{hex, md5};
use tex_engine::{FileKind, Host, HostFile};

use crate::document::Outside;

#[derive(Default)]
struct Content {
    files: BTreeMap<String, Arc<[u8]>>,
    changes: u64,
    bitmap_tag: Option<String>,
}

fn bitmap_name(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if ext.eq_ignore_ascii_case("mf") {
        return true;
    }
    let (dpi, kind) = ext.as_bytes().split_at(ext.len().saturating_sub(2));
    !dpi.is_empty()
        && dpi.iter().all(u8::is_ascii_digit)
        && (kind.eq_ignore_ascii_case(b"pk") || kind.eq_ignore_ascii_case(b"gf"))
}

/// The project directory. Clones share it.
#[derive(Clone, Default)]
pub struct Project(Arc<Mutex<Content>>);

impl Project {
    fn content(&self) -> MutexGuard<'_, Content> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Grows whenever a file is set or removed.
    pub fn changes(&self) -> u64 {
        self.content().changes
    }

    /// TeX's display list names a classic font by its metrics. Its picture
    /// is first loaded later, during PDF export. Invalidate cached previews
    /// on changes to project bitmaps even when the metrics stay identical.
    pub(crate) fn bitmap_tag(&self) -> String {
        let mut content = self.content();
        let Content {
            files, bitmap_tag, ..
        } = &mut *content;
        bitmap_tag
            .get_or_insert_with(|| {
                let mut inputs = Vec::new();
                for (name, data) in files.iter().filter(|(name, _)| bitmap_name(name)) {
                    inputs.extend(md5(name.as_bytes()));
                    inputs.extend(md5(data));
                }
                if inputs.is_empty() {
                    String::new()
                } else {
                    hex(&md5(&inputs))
                }
            })
            .clone()
    }

    /// Adds or replaces a file.
    pub fn set(&self, name: &str, data: Vec<u8>) -> Result<(), String> {
        let name = inner_name(name).ok_or_else(|| format!("not a project file name: {name}"))?;
        let mut content = self.content();
        if bitmap_name(&name) {
            content.bitmap_tag = None;
        }
        content.files.insert(name, data.into());
        content.changes += 1;
        Ok(())
    }

    pub fn remove(&self, name: &str) {
        if let Some(name) = inner_name(name) {
            let mut content = self.content();
            if bitmap_name(&name) {
                content.bitmap_tag = None;
            }
            content.files.remove(&name);
            content.changes += 1;
        }
    }

    pub fn contains(&self, name: &str) -> bool {
        self.content().files.contains_key(name)
    }

    fn find(&self, name: &str) -> Option<HostFile> {
        let name = inner_name(name)?;
        let data = self.content().files.get(&name)?.clone();
        Some(HostFile {
            path: name.into(),
            data,
        })
    }

    /// Projects from systems that ignore the case of file names need this.
    fn find_in_other_case(&self, name: &str) -> Option<HostFile> {
        let name = inner_name(name)?;
        let content = self.content();
        let (found, data) = content
            .files
            .iter()
            .find(|(other, _)| other.eq_ignore_ascii_case(&name))?;
        Some(HostFile {
            path: found.as_str().into(),
            data: data.clone(),
        })
    }
}

/// The name of a kind in the index of the TeX files.
pub fn kind_name(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Tex => "tex",
        FileKind::Tfm => "tfm",
        FileKind::VirtualFont => "vf",
        FileKind::Format => "format",
        FileKind::FontMap => "map",
        FileKind::Encoding => "enc",
        FileKind::Type1 => "type1",
        FileKind::TrueType => "truetype",
        FileKind::Bitmap => "pk",
        FileKind::Image => "image",
        FileKind::Bst => "bst",
        FileKind::Bib => "bib",
        FileKind::IndexStyle => "ist",
    }
}

/// The plain form of a relative name that does not lead out of its directory.
pub fn inner_name(name: &str) -> Option<String> {
    if name.contains(['\0', '\\', '\n', '\r']) || name.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Tells the host that the session has just kept a snapshot, so that nothing is lost
/// when the build pauses now.
#[derive(Clone, Default)]
pub struct AfterPage(Arc<AtomicBool>);

impl AfterPage {
    pub fn mark(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    fn take(&self) -> bool {
        self.0.swap(false, Ordering::Relaxed)
    }
}

pub struct ProjectHost {
    pub project: Project,
    pub outside: Box<dyn Outside>,
    pub after_page: AfterPage,
    /// The time of all project files.
    pub epoch_seconds: i64,
    /// What `outside` answered. A session asks for all files again before each run.
    pub known: HashMap<(String, FileKind), Option<HostFile>>,
}

impl ProjectHost {
    fn find(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        self.project
            .find(name)
            .or_else(|| self.tex_file(name, kind))
            .or_else(|| self.project.find_in_other_case(name))
    }

    /// Use the same resolution as the engine, with no scaling or substitution.
    /// Keep the source path for the log. Never put a generated font in
    /// `known` since a project can replace or remove the GF between builds.
    fn bitmap(&mut self, name: &str) -> Option<HostFile> {
        let base = name.strip_suffix("pk")?;
        let (_, dpi) = base.rsplit_once('.')?;
        let dpi = dpi.parse().ok()?;
        let source = self.find(&format!("{base}gf"), FileKind::Bitmap)?;
        Some(HostFile {
            path: source.path,
            data: crate::gf::make_pk(&source.data, dpi)?.into(),
        })
    }

    fn tex_file(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        // `..` never leads to a file of a TeX tree, not even inside of it.
        let plain = inner_name(name).filter(|_| name.split('/').all(|part| part != ".."))?;
        if let Some(known) = self.known.get(&(plain.clone(), kind)) {
            return known.clone();
        }
        let found = self.outside.tex_file(&plain, kind);
        self.known.insert((plain, kind), found.clone());
        found
    }
}

impl Host for ProjectHost {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        if name == "/dev/null" {
            // Packages open this file to find out which system they run on.
            return Some(HostFile {
                path: name.into(),
                data: Arc::from([]),
            });
        }
        match self.find(name, kind) {
            None if kind == FileKind::Bitmap => self.bitmap(name),
            other => other,
        }
    }

    fn modified(&mut self, name: &str) -> Option<i64> {
        self.project.find(name).map(|_| self.epoch_seconds)
    }

    fn cancelled(&mut self) -> bool {
        self.after_page.take() && self.outside.pause()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap_tag_tracks_font_program_edits() {
        let project = Project::default();
        let empty = project.bitmap_tag();
        project.set("fonts/shape.MF", vec![1]).unwrap();
        let first = project.bitmap_tag();
        assert_ne!(first, empty);
        project.set("main.tex", vec![2]).unwrap();
        assert_eq!(project.bitmap_tag(), first);
        project.set("fonts/shape.MF", vec![2]).unwrap();
        assert_ne!(project.bitmap_tag(), first);
        project.remove("fonts/shape.MF");
        assert_eq!(project.bitmap_tag(), empty);
    }

    #[derive(Default)]
    struct Trees(Arc<Mutex<Vec<String>>>);

    impl Outside for Trees {
        fn tex_file(&mut self, name: &str, _: FileKind) -> Option<HostFile> {
            self.0.lock().unwrap().push(name.to_owned());
            (name == "article.cls").then(|| HostFile {
                path: "/texmf/tex/latex/base/article.cls".into(),
                data: Arc::from(&b"class"[..]),
            })
        }
    }

    fn host() -> (ProjectHost, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let host = ProjectHost {
            project: Project::default(),
            outside: Box::new(Trees(asked.clone())),
            after_page: AfterPage::default(),
            epoch_seconds: 7,
            known: HashMap::new(),
        };
        (host, asked)
    }

    #[test]
    fn names_stay_inside_of_the_project() {
        let inner = |name| inner_name(name);
        assert_eq!(inner("./a//b.tex").as_deref(), Some("a/b.tex"));
        assert_eq!(inner("a/../b.tex").as_deref(), Some("b.tex"));
        for name in [
            "",
            ".",
            "../b",
            "a/../../b",
            "/etc/passwd",
            "a\\b",
            "a\0",
            "a\nb",
        ] {
            assert_eq!(inner(name), None, "{name:?}");
        }
        assert!(Project::default().set("../x.tex", Vec::new()).is_err());
    }

    #[test]
    fn project_files_come_first_and_other_cases_last() {
        let (mut host, _) = host();
        let read = |host: &mut ProjectHost, name| {
            host.read(name, FileKind::Tex)
                .map(|file| (file.path.to_string(), file.data.to_vec()))
        };
        let class = read(&mut host, "article.cls").unwrap();
        assert_eq!(class.0, "/texmf/tex/latex/base/article.cls");
        host.project.set("Article.cls", b"other".to_vec()).unwrap();
        assert_eq!(read(&mut host, "./article.cls").unwrap(), class);
        host.project.set("article.cls", b"mine".to_vec()).unwrap();
        assert_eq!(
            read(&mut host, "article.cls").unwrap(),
            ("article.cls".to_owned(), b"mine".to_vec())
        );
        host.project.set("Figure.tex", Vec::new()).unwrap();
        assert_eq!(read(&mut host, "figure.TEX").unwrap().0, "Figure.tex");
        assert!(read(&mut host, "/dev/null").is_some());
        assert_eq!(host.modified("Figure.tex"), Some(7));
        assert_eq!(host.modified("article.tex"), None);
    }

    #[test]
    fn each_tex_file_is_asked_for_once() {
        let (mut host, asked) = host();
        for name in ["article.cls", "missing.sty", "article.cls", "missing.sty"] {
            host.read(name, FileKind::Tex);
        }
        host.read("../article.cls", FileKind::Tex);
        host.read("base/../article.cls", FileKind::Tex);
        host.read("/usr/share/article.cls", FileKind::Tex);
        assert_eq!(*asked.lock().unwrap(), ["article.cls", "missing.sty"]);
    }
}
