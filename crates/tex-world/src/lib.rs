use std::fs;

use anyhow::{Context, Result, anyhow, bail};
use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};

/// Reads TeX for best-effort preview compilation without mutating the source bytes.
pub fn read_tex_source_lossy(path: &Utf8Path) -> std::io::Result<String> {
    let bytes = fs::read(path.as_std_path())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TexLiveVersion {
    Tl2023,
    #[default]
    Tl2025,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CompilerMode {
    #[default]
    PdfLatex,
    LatexDvipsPs2Pdf,
    XeLatex,
    LuaLatex,
}

impl CompilerMode {
    /// Accepts latexd's own names, arXiv's `process.compiler` values, and the
    /// program names used by editor magic comments.
    fn parse(name: &str) -> Option<Self> {
        let normalized = name
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        match normalized.as_str() {
            "pdflatex" => Some(Self::PdfLatex),
            "latex" | "latexdvips" | "latexdvipsps2pdf" => Some(Self::LatexDvipsPs2Pdf),
            "xelatex" => Some(Self::XeLatex),
            "lualatex" => Some(Self::LuaLatex),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceUsage {
    #[serde(alias = "append")]
    Include,
    Toplevel,
    /// Present in the directory, but not part of the document.
    Ignore,
}

impl Default for SourceUsage {
    fn default() -> Self {
        Self::Include
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEntry {
    pub path: Utf8PathBuf,
    pub usage: SourceUsage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectManifest {
    pub compiler: CompilerMode,
    /// Nothing in the project tells the compiler, so this is only the most likely one.
    pub compiler_is_assumed: bool,
    pub texlive_version: TexLiveVersion,
    pub compile_from_root: bool,
    pub allow_shell_escape: bool,
    pub supported_image_exts: Vec<String>,
    pub sources: Vec<SourceEntry>,
    pub toplevels: Vec<Utf8PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ProjectWorld {
    pub root: Utf8PathBuf,
    /// The main file, if the user has chosen it.
    pub main: Option<Utf8PathBuf>,
    pub manifest: ProjectManifest,
}

/// Both latexd's manifest and the `00README.json` that arXiv writes into source
/// packages: `{"process": {"compiler": …}, "sources": [{"filename": …}]}`.
#[derive(Debug, Deserialize)]
struct RawManifest {
    compiler: Option<String>,
    process: Option<RawProcess>,
    texlive_version: Option<RawVersion>,
    compile_from_root: Option<bool>,
    allow_shell_escape: Option<bool>,
    supported_image_exts: Option<Vec<String>>,
    #[serde(default)]
    sources: Vec<RawSourceEntry>,
    #[serde(default)]
    toplevel: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawProcess {
    compiler: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawVersion {
    Number(u32),
    Name(String),
}

impl RawVersion {
    fn resolve(&self) -> TexLiveVersion {
        let year = match self {
            Self::Number(year) => Some(*year),
            Self::Name(name) => name.trim_start_matches("tl").parse().ok(),
        };
        match year {
            Some(..=2023) => TexLiveVersion::Tl2023,
            _ => TexLiveVersion::default(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawSourceEntry {
    Path(String),
    Detailed {
        #[serde(alias = "filename")]
        path: String,
        #[serde(default)]
        usage: SourceUsage,
    },
}

impl ProjectWorld {
    pub fn load(root: impl Into<Utf8PathBuf>) -> Result<Self> {
        let root = root.into();
        let manifest = ProjectManifest::discover(&root)?;
        Ok(Self {
            root,
            main: None,
            manifest,
        })
    }

    /// Takes `main` for the document, whatever the project names or seems to be.
    pub fn load_document(root: impl Into<Utf8PathBuf>, main: &Utf8Path) -> Result<Self> {
        let root = root.into();
        let main = normalize_relative_path(main)?;
        if !root.join(&main).is_file() {
            bail!("the main file {main} does not exist in {root}");
        }
        let manifest = ProjectManifest::discover_document(&root, Some(&main))?;
        Ok(Self {
            root,
            main: Some(main),
            manifest,
        })
    }

    pub fn resolve_path(&self, base_file: &Utf8Path, target: &str) -> Result<Utf8PathBuf> {
        let base_dir = base_file.parent().unwrap_or_else(|| Utf8Path::new(""));
        let joined = base_dir.join(target);
        normalize_relative_path(&joined)
    }

    pub fn resolve_local_file(&self, target: &str) -> Result<Utf8PathBuf> {
        normalize_relative_path(Utf8Path::new(target))
    }

    pub fn resolve_graphics(&self, base_file: &Utf8Path, target: &str) -> Result<Utf8PathBuf> {
        let resolved = self.resolve_path(base_file, target)?;
        if resolved.extension().is_some_and(|resolved_extension| {
            self.manifest
                .supported_image_exts
                .iter()
                .any(|extension| extension.eq_ignore_ascii_case(resolved_extension))
        }) || self.root.join(&resolved).exists()
        {
            return Ok(resolved);
        }

        for extension in &self.manifest.supported_image_exts {
            let candidate = Utf8PathBuf::from(format!("{resolved}.{extension}"));
            if self.root.join(&candidate).exists() {
                return Ok(candidate);
            }
        }

        bail!(
            "could not resolve graphics target `{target}` under {}",
            self.root.join(&resolved)
        )
    }
}

impl ProjectManifest {
    pub fn discover(root: &Utf8Path) -> Result<Self> {
        Self::discover_document(root, None)
    }

    /// Without `main`, the document is the one that the manifest names, or that looks most like a
    /// complete paper.
    pub fn discover_document(root: &Utf8Path, main: Option<&Utf8Path>) -> Result<Self> {
        let mut raw_manifest = None;
        for candidate in ["00README.yaml", "00README.yml", "00README.json", "00README"] {
            let path = root.join(candidate);
            if !path.exists() {
                continue;
            }

            let contents = fs::read_to_string(&path)
                .with_context(|| format!("failed to read manifest file {}", path))?;
            raw_manifest = Some(if candidate.ends_with(".json") {
                serde_json::from_str::<RawManifest>(&contents)
                    .with_context(|| format!("failed to parse json manifest {}", path))?
            } else {
                serde_yaml::from_str::<RawManifest>(&contents)
                    .with_context(|| format!("failed to parse yaml manifest {}", path))?
            });
            break;
        }

        let declared_compiler = raw_manifest
            .as_ref()
            .and_then(|manifest| {
                manifest.compiler.as_deref().or(manifest
                    .process
                    .as_ref()
                    .and_then(|process| process.compiler.as_deref()))
            })
            .map(|name| {
                CompilerMode::parse(name)
                    .ok_or_else(|| anyhow!("unsupported compiler `{name}` in the project manifest"))
            })
            .transpose()?;
        let mut toplevels = match &raw_manifest {
            Some(raw_manifest) => raw_manifest.toplevels()?,
            None => Vec::new(),
        };
        let detected = match main {
            Some(main) => !toplevels.iter().any(|toplevel| toplevel == main),
            None => toplevels.is_empty(),
        };
        if let Some(main) = main {
            toplevels = vec![main.to_owned()];
        } else if detected {
            toplevels.push(detect_toplevel(root)?);
        }
        let known_compiler = declared_compiler.or_else(|| {
            let source = read_tex_source_lossy(&root.join(&toplevels[0])).ok()?;
            declared_program(&source).or_else(|| required_engine(&source))
        });
        let compiler_is_assumed = known_compiler.is_none();
        let compiler = known_compiler.unwrap_or_default();
        let supported_image_exts = raw_manifest
            .as_ref()
            .and_then(|manifest| manifest.supported_image_exts.clone())
            .unwrap_or_else(|| match compiler {
                CompilerMode::PdfLatex | CompilerMode::XeLatex | CompilerMode::LuaLatex => {
                    vec![
                        "pdf".to_string(),
                        "png".to_string(),
                        "jpg".to_string(),
                        "jpeg".to_string(),
                    ]
                }
                CompilerMode::LatexDvipsPs2Pdf => vec!["eps".to_string(), "ps".to_string()],
            });

        // A document found in a subdirectory resolves its inputs from there.
        let compile_from_root = !detected
            || toplevels[0]
                .parent()
                .is_none_or(|parent| parent.as_str().is_empty());
        let Some(raw_manifest) = raw_manifest else {
            return Ok(Self {
                compiler,
                compiler_is_assumed,
                texlive_version: TexLiveVersion::default(),
                compile_from_root,
                allow_shell_escape: false,
                supported_image_exts,
                sources: toplevels
                    .iter()
                    .map(|path| SourceEntry {
                        path: path.clone(),
                        usage: SourceUsage::Toplevel,
                    })
                    .collect(),
                toplevels,
            });
        };
        Ok(Self {
            compiler,
            compiler_is_assumed,
            texlive_version: raw_manifest
                .texlive_version
                .as_ref()
                .map(RawVersion::resolve)
                .unwrap_or_default(),
            compile_from_root: raw_manifest.compile_from_root.unwrap_or(compile_from_root),
            allow_shell_escape: raw_manifest.allow_shell_escape.unwrap_or(false),
            supported_image_exts,
            sources: raw_manifest.source_entries()?,
            toplevels,
        })
    }
}

impl RawManifest {
    fn source_entries(&self) -> Result<Vec<SourceEntry>> {
        self.sources
            .iter()
            .map(|source| {
                let (path, usage) = match source {
                    RawSourceEntry::Path(path) => (path, SourceUsage::Include),
                    RawSourceEntry::Detailed { path, usage } => (path, *usage),
                };
                Ok(SourceEntry {
                    path: normalize_relative_path(Utf8Path::new(path))
                        .with_context(|| format!("invalid source path `{path}`"))?,
                    usage,
                })
            })
            .collect()
    }

    fn toplevels(&self) -> Result<Vec<Utf8PathBuf>> {
        let mut toplevels = self
            .source_entries()?
            .into_iter()
            .filter(|source| source.usage == SourceUsage::Toplevel)
            .map(|source| source.path)
            .collect::<Vec<_>>();
        for toplevel in &self.toplevel {
            toplevels.push(
                normalize_relative_path(Utf8Path::new(toplevel))
                    .with_context(|| format!("invalid toplevel path `{toplevel}`"))?,
            );
        }
        Ok(toplevels)
    }
}

/// Directories below the root that are searched for a document.
const DETECTION_DEPTH: usize = 2;

/// Finds the document of a project without a manifest: `main.tex`, or the file
/// that looks most like a complete paper.
fn detect_toplevel(root: &Utf8Path) -> Result<Utf8PathBuf> {
    if root.join("main.tex").exists() {
        return Ok(Utf8PathBuf::from("main.tex"));
    }
    let mut candidates = Vec::new();
    let mut directories = vec![(Utf8PathBuf::new(), 0usize)];
    while let Some((directory, depth)) = directories.pop() {
        let Ok(entries) = root.join(&directory).read_dir_utf8() else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.starts_with('.') {
                continue;
            }
            let path = directory.join(name);
            let Ok(metadata) = fs::metadata(entry.path()) else {
                continue;
            };
            if metadata.is_dir() {
                if depth < DETECTION_DEPTH {
                    directories.push((path, depth + 1));
                }
            } else if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("tex"))
                && let Some(rank) = document_rank(root, &path)
            {
                candidates.push((depth, rank, path));
            }
        }
    }
    candidates.sort();
    candidates
        .into_iter()
        .next()
        .map(|(_, _, path)| path)
        .with_context(|| {
            format!(
                "no manifest file found in {root}, main.tex is missing, and no other file \
                 contains a complete LaTeX document"
            )
        })
}

/// Lower ranks are more likely to be the paper itself. `None` for fragments.
fn document_rank(root: &Utf8Path, path: &Utf8Path) -> Option<[bool; 3]> {
    let source = read_tex_source_lossy(&root.join(path)).ok()?;
    let mut class = None;
    let mut has_body = false;
    for line in source.lines() {
        let line = strip_comment(line);
        if class.is_none()
            && let Some(position) = line
                .find("\\documentclass")
                .or_else(|| line.find("\\documentstyle"))
        {
            class = Some(line[position..].to_owned());
        }
        has_body |= line.contains("\\begin{document}");
    }
    let class = class.filter(|_| has_body)?;
    // Figures and chapters that can also be compiled on their own.
    let partial = class.contains("{standalone}") || class.contains("{subfiles}");
    let has_bibliography = root.join(path.with_extension("bbl")).exists();
    let conventional = matches!(
        path.file_stem().map(str::to_ascii_lowercase).as_deref(),
        Some("main" | "ms" | "paper" | "article" | "manuscript" | "thesis")
    );
    Some([partial, !has_bibliography, !conventional])
}

fn strip_comment(line: &str) -> &str {
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        match character {
            '%' if !escaped => return &line[..index],
            '\\' => escaped = !escaped,
            _ => escaped = false,
        }
    }
    line
}

/// The engine named by a `% !TeX program = xelatex` line near the top.
fn declared_program(source: &str) -> Option<CompilerMode> {
    source.lines().take(20).find_map(|line| {
        let comment = line.trim_start().strip_prefix('%')?;
        let (key, value) = comment.split_once('=')?;
        let key = key
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect::<String>()
            .to_ascii_lowercase();
        matches!(key.as_str(), "!texprogram" | "!texts-program")
            .then(|| CompilerMode::parse(value.trim()))
            .flatten()
    })
}

/// Packages that write other commands into the output for dvips than for pdfLaTeX.
const DRIVEN: [&str; 5] = ["color", "graphics", "graphicx", "hyperref", "xcolor"];

/// Packages for LuaTeX with names that do not begin with `lua`.
const FOR_LUATEX: [&str; 19] = [
    "combofont",
    "emojicite",
    "gitinfo-lua",
    "linebreaker",
    "nodetree",
    "odsfile",
    "penlightplus",
    "piton",
    "placeat",
    "pyluatex",
    "scikgtex",
    "selnolig",
    "showhyphenation",
    "showkerning",
    "spacekern",
    "SympyCalc",
    "truthtable",
    "unitconv",
    "yamlvars",
];

fn needs_luatex(name: &str) -> bool {
    // These two also work with others.
    (name.starts_with("lua") && !["luatex85", "luainputenc"].contains(&name))
        || FOR_LUATEX.contains(&name)
}

/// The engine that a document needs because its preamble has a package or an option
/// that does not work with pdfLaTeX. Documents that test for the engine themselves
/// are meant for several, and work with the default.
fn required_engine(source: &str) -> Option<CompilerMode> {
    let mut preamble = String::new();
    for line in source.lines().map(strip_comment) {
        let (before, begins) = match line.split_once("\\begin{document}") {
            Some((before, _)) => (before, true),
            None => (line, false),
        };
        preamble.extend([before, "\n"]);
        if begins {
            break;
        }
    }
    let lowercase = preamble.to_ascii_lowercase();
    if ["pdftex", "xetex", "luatex", "tutex", "pdf", "engine"]
        .iter()
        .any(|engine| lowercase.contains(&format!("\\if{engine}")))
    {
        return None;
    }
    let mut packages = Vec::new();
    let mut dvips = false;
    let mut luatex = ["\\directlua", "\\luadirect", "\\luaexec"]
        .iter()
        .any(|command| preamble.contains(command));
    for command in ["\\usepackage", "\\RequirePackage", "\\documentclass"] {
        for (position, _) in preamble.match_indices(command) {
            let arguments = preamble[position + command.len()..].trim_start();
            let (options, names) = match arguments.strip_prefix('[') {
                Some(options) => options.split_once(']').unwrap_or_default(),
                None => ("", arguments),
            };
            let Some((names, _)) = names
                .trim_start()
                .strip_prefix('{')
                .and_then(|names| names.split_once('}'))
            else {
                continue;
            };
            let names = names.split(',').map(str::trim);
            let class = command == "\\documentclass";
            dvips |= options.split(',').any(|option| option.trim() == "dvips")
                && (class || names.clone().any(|name| DRIVEN.contains(&name)));
            if class {
                // Those of LuaTeX-ja.
                luatex |= names.clone().any(|name| name.starts_with("ltj"));
            } else {
                packages.extend(names.map(str::to_owned));
            }
        }
    }
    let loads = |names: &[&str]| packages.iter().any(|name| names.contains(&name.as_str()));
    if luatex || packages.iter().any(|name| needs_luatex(name)) {
        Some(CompilerMode::LuaLatex)
    } else if loads(&["fontspec", "unicode-math", "mathspec", "xltxtra", "xeCJK"]) {
        Some(CompilerMode::XeLatex)
    } else if loads(&[
        "auto-pst-pdf",
        "pst-pdf",
        "pstricks-pdf",
        "pdftricks",
        "pdftricks2",
        "pstool",
    ]) {
        None
    } else {
        let pstricks = |name: &String| name == "pstricks" || name.starts_with("pst-");
        (dvips || packages.iter().any(pstricks)).then_some(CompilerMode::LatexDvipsPs2Pdf)
    }
}

pub fn normalize_relative_path(path: &Utf8Path) -> Result<Utf8PathBuf> {
    let mut normalized = Utf8PathBuf::new();
    for component in path.components() {
        match component {
            Utf8Component::Normal(part) => normalized.push(part),
            Utf8Component::CurDir => {}
            Utf8Component::ParentDir => {
                if !normalized.pop() {
                    bail!("path `{path}` escapes the project root");
                }
            }
            Utf8Component::RootDir | Utf8Component::Prefix(_) => {
                return Err(anyhow!(
                    "path `{path}` must be relative to the project root"
                ));
            }
        }
    }

    if normalized.as_str().is_empty() {
        bail!("path `{path}` resolves to an empty relative path");
    }

    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use camino::Utf8PathBuf;
    use tempfile::tempdir;

    use super::{
        CompilerMode, ProjectManifest, ProjectWorld, SourceUsage, TexLiveVersion,
        normalize_relative_path, read_tex_source_lossy,
    };

    #[test]
    fn tex_source_reader_preserves_valid_text_and_replaces_invalid_utf8() {
        let tempdir = tempdir().expect("tempdir");
        let path =
            Utf8PathBuf::from_path_buf(tempdir.path().join("legacy.tex")).expect("utf8 temp path");
        fs::write(&path, b"before\xa0after").expect("write legacy source");

        let source = read_tex_source_lossy(&path).expect("read legacy source");

        assert_eq!(source, "before\u{fffd}after");
    }

    #[test]
    fn parses_yaml_manifest_and_collects_toplevels() {
        let tempdir = tempdir().expect("tempdir");
        let root =
            Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 temp path");
        fs::write(
            root.join("00README.yaml"),
            r#"
compiler: pdf_latex
texlive_version: tl2023
compile_from_root: true
sources:
  - path: main.tex
    usage: toplevel
  - path: sections/intro.tex
    usage: include
"#,
        )
        .expect("write manifest");

        let manifest = ProjectManifest::discover(&root).expect("manifest");

        assert_eq!(manifest.compiler, CompilerMode::PdfLatex);
        assert_eq!(manifest.texlive_version, TexLiveVersion::Tl2023);
        assert_eq!(manifest.toplevels, vec![Utf8PathBuf::from("main.tex")]);
        assert_eq!(manifest.sources[1].usage, SourceUsage::Include);
    }

    #[test]
    fn parses_json_manifest_with_explicit_toplevel_list() {
        let tempdir = tempdir().expect("tempdir");
        let root =
            Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 temp path");
        fs::write(
            root.join("00README.json"),
            r#"{
  "compiler": "xe_latex",
  "toplevel": ["paper/main.tex"],
  "supported_image_exts": ["pdf", "png"]
}"#,
        )
        .expect("write manifest");

        let manifest = ProjectManifest::discover(&root).expect("manifest");

        assert_eq!(manifest.compiler, CompilerMode::XeLatex);
        assert_eq!(
            manifest.toplevels,
            vec![Utf8PathBuf::from("paper/main.tex")]
        );
        assert_eq!(
            manifest.supported_image_exts,
            vec!["pdf".to_string(), "png".to_string()]
        );
    }

    #[test]
    fn rejects_root_escape_during_normalization() {
        let error =
            normalize_relative_path("../outside.tex".into()).expect_err("root escape should fail");
        assert!(error.to_string().contains("escapes the project root"));
    }

    #[test]
    fn resolves_graphics_using_compiler_extension_priority() {
        let tempdir = tempdir().expect("tempdir");
        let root =
            Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 temp path");
        fs::create_dir_all(root.join("figures")).expect("figures dir");
        fs::write(
            root.join("00README.yaml"),
            r#"
compiler: pdf_latex
toplevel:
  - main.tex
"#,
        )
        .expect("write manifest");
        fs::write(root.join("figures/plot.png"), b"png").expect("plot png");
        fs::write(root.join("figures/plot.pdf"), b"pdf").expect("plot pdf");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let resolved = world
            .resolve_graphics("sections/body.tex".into(), "../figures/plot")
            .expect("resolved graphic");

        assert_eq!(resolved, Utf8PathBuf::from("figures/plot.pdf"));
    }

    #[test]
    fn resolves_graphics_with_dotted_extensionless_names() {
        let tempdir = tempdir().expect("tempdir");
        let root =
            Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 temp path");
        fs::create_dir_all(root.join("figures")).expect("figures dir");
        fs::write(root.join("main.tex"), b"\\documentclass{article}").expect("main tex");
        fs::write(root.join("figures/plot.v2.png"), b"png").expect("plot png");
        fs::write(root.join("figures/figure.old.pdf"), b"pdf").expect("figure pdf");

        let world = ProjectWorld::load(root).expect("world");

        assert_eq!(
            world
                .resolve_graphics("main.tex".into(), "figures/plot.v2")
                .expect("dotted png"),
            Utf8PathBuf::from("figures/plot.v2.png")
        );
        assert_eq!(
            world
                .resolve_graphics("main.tex".into(), "figures/figure.old")
                .expect("dotted pdf"),
            Utf8PathBuf::from("figures/figure.old.pdf")
        );
    }

    #[test]
    fn falls_back_to_main_tex_without_manifest() {
        let tempdir = tempdir().expect("tempdir");
        let root =
            Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 temp path");
        fs::write(root.join("main.tex"), b"\\documentclass{article}").expect("main tex");

        let manifest = ProjectManifest::discover(&root).expect("manifest");

        assert_eq!(manifest.toplevels, vec![Utf8PathBuf::from("main.tex")]);
    }

    fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, Utf8PathBuf) {
        let directory = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(directory.path().to_path_buf()).expect("utf8 path");
        for (path, contents) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            fs::write(path, contents).expect("project file");
        }
        (directory, root)
    }

    #[test]
    fn reads_the_manifest_arxiv_writes_into_source_packages() {
        let (_directory, root) = project(&[
            (
                "00README.json",
                r#"{"sources":[{"usage":"toplevel","filename":"paper.tex"},
                    {"usage":"ignore","filename":"refs.bib"}],
                    "spec_version":1,"texlive_version":"2023","process":{"compiler":"lualatex"}}"#,
            ),
            ("paper.tex", ""),
        ]);
        let manifest = ProjectManifest::discover(&root).expect("manifest");
        assert_eq!(manifest.compiler, CompilerMode::LuaLatex);
        assert_eq!(manifest.texlive_version, TexLiveVersion::Tl2023);
        assert_eq!(manifest.toplevels, vec![Utf8PathBuf::from("paper.tex")]);
        assert_eq!(manifest.sources[1].usage, SourceUsage::Ignore);
        assert!(manifest.compile_from_root);

        fs::write(
            root.join("00README.json"),
            r#"{"process":{"compiler":"pdftex"}}"#,
        )
        .expect("manifest");
        let error = ProjectManifest::discover(&root).expect_err("plain TeX is not supported");
        assert!(error.to_string().contains("pdftex"));
    }

    #[test]
    fn finds_the_paper_among_fragments_and_standalone_figures() {
        let document = "\\documentclass{article}\n\\begin{document}\n\\end{document}\n";
        let (_directory, root) = project(&[
            ("intro.tex", "% \\documentclass{article}\n\\begin{document}"),
            (
                "figure.tex",
                "\\documentclass{standalone}\n\\begin{document}\\end{document}",
            ),
            ("supplement.tex", document),
            ("submission.tex", document),
            ("submission.bbl", ""),
            ("old/main.tex", document),
        ]);
        let manifest = ProjectManifest::discover(&root).expect("manifest");
        assert_eq!(
            manifest.toplevels,
            vec![Utf8PathBuf::from("submission.tex")]
        );
        assert!(manifest.compile_from_root);
    }

    #[test]
    fn the_user_can_choose_another_document() {
        let document = "\\documentclass{article}\n\\begin{document}\n\\end{document}\n";
        let supplement = format!("% !TeX program = xelatex\n{document}");
        let (_directory, root) = project(&[
            ("main.tex", document),
            ("supplement.tex", &supplement),
            ("notes/notes.tex", document),
        ]);
        let load = |main: &str| ProjectWorld::load_document(root.clone(), main.into());
        let manifest = load("./supplement.tex").expect("supplement").manifest;
        assert_eq!(manifest.toplevels, ["supplement.tex"]);
        assert_eq!(manifest.compiler, CompilerMode::XeLatex);
        assert!(
            !load("notes/notes.tex")
                .expect("notes")
                .manifest
                .compile_from_root
        );
        assert!(load("missing.tex").is_err());
        assert!(load("../main.tex").is_err());

        fs::write(
            root.join("00README.json"),
            r#"{"sources":[{"usage":"toplevel","filename":"main.tex"},
                {"usage":"toplevel","filename":"notes/notes.tex"}],"process":{"compiler":"lualatex"}}"#,
        )
        .expect("manifest");
        let manifest = load("notes/notes.tex").expect("notes").manifest;
        assert_eq!(manifest.toplevels, ["notes/notes.tex"]);
        assert_eq!(manifest.compiler, CompilerMode::LuaLatex);
        assert!(manifest.compile_from_root);
    }

    #[test]
    fn packages_that_pdflatex_rejects_select_another_engine() {
        let compiler = |preamble: &str| {
            let source = format!(
                "\\documentclass{{article}}\n{preamble}\n\\begin{{document}}\n\\usepackage{{fontspec}}"
            );
            let (_directory, root) = project(&[("main.tex", &source)]);
            ProjectManifest::discover(&root).expect("manifest").compiler
        };
        for (preamble, expected) in [
            ("\\usepackage{amsmath}", CompilerMode::PdfLatex),
            ("% \\usepackage{fontspec}", CompilerMode::PdfLatex),
            ("\\usepackage{fontspec}", CompilerMode::XeLatex),
            (
                "\\usepackage[bold-style=ISO]{amsmath, unicode-math}",
                CompilerMode::XeLatex,
            ),
            (
                "\\usepackage{fontspec}\\usepackage{luacode}",
                CompilerMode::LuaLatex,
            ),
            ("\\usepackage[draft]{luatodonotes}", CompilerMode::LuaLatex),
            ("\\usepackage{piton}", CompilerMode::LuaLatex),
            ("\\usepackage{luatex85}", CompilerMode::PdfLatex),
            (
                "\\newcommand\\now{\\directlua{tex.print(os.date())}}",
                CompilerMode::LuaLatex,
            ),
            (
                "\\usepackage{iftex}\n\\ifPDFTeX\\else\\usepackage{fontspec}\\fi",
                CompilerMode::PdfLatex,
            ),
            (
                "\\usepackage{pstricks,pst-node}",
                CompilerMode::LatexDvipsPs2Pdf,
            ),
            (
                "\\usepackage{pst-node}\\usepackage{auto-pst-pdf}",
                CompilerMode::PdfLatex,
            ),
            (
                "\\usepackage[%\n  a4paper,\n  dvips\n]{graphicx}",
                CompilerMode::LatexDvipsPs2Pdf,
            ),
            ("\\usepackage[dvips]{geometry}", CompilerMode::PdfLatex),
        ] {
            assert_eq!(compiler(preamble), expected, "{preamble}");
        }
    }

    #[test]
    fn a_detected_nested_document_compiles_from_its_own_directory() {
        let (_directory, root) = project(&[(
            "paper/article.tex",
            "%!TEX TS-program = xelatex\n\\documentclass{article}\\begin{document}",
        )]);
        let manifest = ProjectManifest::discover(&root).expect("manifest");
        assert_eq!(
            manifest.toplevels,
            vec![Utf8PathBuf::from("paper/article.tex")]
        );
        assert_eq!(manifest.compiler, CompilerMode::XeLatex);
        assert!(!manifest.compile_from_root);

        fs::remove_file(root.join("paper/article.tex")).expect("remove");
        assert!(ProjectManifest::discover(&root).is_err());
    }
}
