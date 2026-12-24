//! Edits a real project repeatedly and compares every incremental build with an
//! independent clean build. The PDFs must be identical apart from the document
//! ID, which hashes the working directory.
//!
//! Usage: differential <project> <toplevel> <pdflatex|xelatex|lualatex|latex> <edits> [seed]
//! Prints one JSON object. The project itself is only read. `DIFFERENTIAL_KEEP`
//! names a directory for PDFs that differ, and `DIFFERENTIAL_ONLY_TIME=1` skips
//! the clean builds, but notes when drafts are ready and keeps the last complete one.
//! `DIFFERENTIAL_PLAIN=1` makes them without checkpoints, with the installed engine
//! in any case. `DIFFERENTIAL_START=0.1` edits only the first tenth of the text, so
//! that a long part of the document follows. `DIFFERENTIAL_SHELL_ESCAPE=1` lets the
//! document run any command.

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use tex_native_session::{
    BuildReport, Cancel, DocumentBuilder, DocumentConfig, DraftDocument, EngineKind, RunError,
    SourceFile, checkpoints_supported, diagnostics::Severity,
};

fn main() -> Result<()> {
    let args = std::env::args().collect::<Vec<_>>();
    let project = Utf8PathBuf::from(args.get(1).context("missing project")?);
    let toplevel = Utf8PathBuf::from(args.get(2).context("missing toplevel")?);
    let engine = match args.get(3).map(String::as_str) {
        Some("pdflatex") => EngineKind::PdfLatex,
        Some("xelatex") => EngineKind::XeLatex,
        Some("lualatex") => EngineKind::LuaLatex,
        Some("latex") => EngineKind::LatexDvips,
        other => bail!("unknown engine {other:?}"),
    };
    let edits: usize = args.get(4).context("missing edit count")?.parse()?;
    let mut random = Random(args.get(5).map_or(Ok(1), |seed| seed.parse())?);
    let only_time = std::env::var_os("DIFFERENTIAL_ONLY_TIME").is_some();

    let keep = std::env::var_os("DIFFERENTIAL_KEEP").map(PathBuf::from);

    let scratch = tempfile::tempdir()?;
    let base = Utf8Path::from_path(scratch.path()).context("temporary path is not UTF-8")?;
    let live = base.join("project");
    copy_tree(&project, &live)?;
    let plain = std::env::var_os("DIFFERENTIAL_PLAIN").is_some();
    let from_root = names_toplevel(&project, &toplevel);
    let configuration = |name: &str| {
        let mut config = DocumentConfig::new(base.join(name), engine, toplevel.clone());
        config.epoch = Some(1_700_000_000);
        if from_root {
            config.directory = Utf8PathBuf::new();
        }
        config.shell_escape = std::env::var_os("DIFFERENTIAL_SHELL_ESCAPE").is_some();
        config.limits.use_checkpoints = !plain || name == "live";
        config
    };
    let mut builder = DocumentBuilder::new(configuration("live"))?;
    let checkpoints = builder.wait_for_checkpoints();
    let start = Instant::now();
    let mut discard = |draft: DraftDocument| drop(fs::remove_file(draft.pdf));
    let cold = builder.build_with_drafts(
        &sources(&live)?,
        only_time.then_some(&mut discard),
        &Cancel::default(),
    )?;
    let cold_ms = elapsed(start);
    let mut steps = Vec::new();
    let mut matched = 0;

    // Edit the file that holds most of the body.
    let target = cold
        .inputs
        .iter()
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("tex"))
        })
        .filter_map(|path| Some((body_lines(&live, path)?, path.clone())))
        .max_by_key(|(lines, _)| lines.len());
    if let Some((_, target)) = target
        && cold.pdf.is_some()
    {
        let document = Document {
            original: &project,
            live: &live,
            toplevel: &toplevel,
            target: &target,
            start: std::env::var("DIFFERENTIAL_START").map_or(Ok(1.0), |part| part.parse())?,
            // Runs also read files that they have generated.
            inputs: cold
                .inputs
                .iter()
                .filter(|path| project.join(path).exists())
                .cloned()
                .collect(),
        };
        for step in 0..edits {
            let kind = document.edit(step, &mut random)?;
            let inputs = sources(&live)?;
            // Somebody who types gives it time.
            while builder.is_recording() {
                std::thread::sleep(Duration::from_millis(20));
            }
            let start = Instant::now();
            let (mut drafts, mut complete) = (Vec::new(), Vec::new());
            let mut deliver = |draft: DraftDocument| {
                if draft.complete {
                    complete.push(elapsed(start));
                    if let Some(directory) = &keep {
                        let _ = fs::copy(&draft.pdf, directory.join(format!("{step}-draft.pdf")));
                    }
                } else {
                    drafts.push(elapsed(start));
                }
                let _ = fs::remove_file(draft.pdf);
            };
            let built = builder.build_with_drafts(
                &inputs,
                only_time.then_some(&mut deliver),
                &Cancel::default(),
            );
            let report = match built {
                Err(RunError::TimedOut) => {
                    // The edit may have made a loop. Then a clean build does not end either.
                    let clean = DocumentBuilder::new(configuration("clean"))?
                        .build(&inputs, &Cancel::default());
                    let same = matches!(clean, Err(RunError::TimedOut));
                    matched += usize::from(same);
                    steps.push(serde_json::json!({"kind": kind, "endless": true, "same": same}));
                    document.revert()?;
                    continue;
                }
                result => result.with_context(|| format!("edit {step} ({kind})"))?,
            };
            let wall_ms = elapsed(start);
            if only_time && let (Some(directory), Some(pdf)) = (&keep, &report.pdf) {
                fs::copy(pdf, directory.join(format!("{step}-live.pdf")))?;
            }
            let mut result = serde_json::json!({
                "kind": kind, "wall_ms": wall_ms, "passes": report.passes, "drafts_ms": drafts,
                "complete_drafts_ms": complete,
                "tools": report.tools, "errors": report.has_errors(),
                "converged": report.converged, "checkpoints": builder.checkpoint_count(),
            });
            if !only_time {
                let start = Instant::now();
                let clean = DocumentBuilder::new(configuration("clean"))?
                    .build(&inputs, &Cancel::default())?;
                let same = if engine == EngineKind::LatexDvips && !cfg!(target_os = "linux") {
                    // There, Ghostscript writes the time in many forms.
                    page_contents(&report)? == page_contents(&clean)?
                } else {
                    same_output(&report, &clean, plain)?
                };
                matched += usize::from(same);
                if !same {
                    // Often one of the two has an error that the other does not have.
                    let errors = |report: &BuildReport| {
                        let messages = report.messages.iter();
                        messages
                            .filter(|message| message.severity == Severity::Error)
                            .cloned()
                            .collect::<Vec<_>>()
                    };
                    result["messages"] = serde_json::json!([errors(&report), errors(&clean)]);
                }
                if !same && let Some(directory) = &keep {
                    for (name, report) in [("live", &report), ("clean", &clean)] {
                        if let Some(pdf) = &report.pdf {
                            fs::copy(pdf, directory.join(format!("{step}-{name}.pdf")))?;
                            let log = directory.join(format!("{step}-{name}.log"));
                            let _ = fs::copy(pdf.with_extension("log"), log);
                        }
                    }
                    let kept = directory.join(format!("{step}-project"));
                    copy_tree(&live, Utf8Path::from_path(&kept).context("path")?)?;
                }
                result["same"] = same.into();
                result["clean_ms"] = elapsed(start).into();
                result["clean_passes"] = clean.passes.len().into();
                result["clean_converged"] = clean.converged.into();
            }
            steps.push(result);
        }
    }
    let mut messages = cold.messages.iter().collect::<Vec<_>>();
    messages.sort_by_key(|message| message.severity != Severity::Error);
    println!(
        "{}",
        serde_json::json!({
            "pdf": cold.pdf.is_some(), "copies_processes": checkpoints_supported(),
        "with_checkpoints": checkpoints, "cold_ms": cold_ms, "cold_passes": cold.passes,
            "cold_tools": cold.tools, "converged": cold.converged, "errors": cold.has_errors(),
            "messages": &messages[..messages.len().min(3)],
            "edits": steps.len(), "matched": matched, "steps": steps,
        })
    );
    Ok(())
}

fn elapsed(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e3
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((value ^ (value >> 31)) % limit.max(1) as u64) as usize
    }
}

/// Lines of ordinary prose, as (start, end) byte ranges. Papers with commands or an indent in almost
/// every line have lines that begin with ordinary words.
fn body_lines(root: &Utf8Path, path: &Utf8Path) -> Option<Vec<(usize, usize)>> {
    let bytes = fs::read(root.join(path)).ok()?;
    let start = find(&bytes, b"\\begin{document}").unwrap_or(0);
    let (mut lines, mut mixed) = (Vec::new(), Vec::new());
    let mut offset = 0;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        let prose = line.len() > 60
            && line[0].is_ascii_alphabetic()
            && !line.contains(&b'\\')
            && !line.contains(&b'$')
            && !line.contains(&b'%')
            && !line.contains(&b'&')
            && !line.contains(&b'{');
        let indent = line.len() - line.trim_ascii_start().len();
        let words = line[indent..].split(|byte| *byte == b' ').take(4);
        let begins_with_words = line.len() - indent > 60
            && !line.contains(&b'%')
            && !line.contains(&b'&')
            && words.flatten().all(u8::is_ascii_alphabetic);
        if offset >= start {
            let end = offset + line.len();
            lines.extend(prose.then_some((offset, end)));
            mixed.extend(begins_with_words.then_some((offset + indent, end)));
        }
        offset += line.len();
    }
    Some(if lines.len() < 5 && mixed.len() > lines.len() {
        mixed
    } else {
        lines
    })
}

const KINDS: [&str; 18] = [
    "word",
    "letter",
    "math",
    "paragraph",
    "section",
    "error",
    "repair",
    "citation",
    "reference",
    "footnote",
    "figure size",
    "image",
    "delete",
    "bibliography",
    "macro",
    "layout",
    "package",
    "revert",
];

struct Document<'a> {
    original: &'a Utf8Path,
    live: &'a Utf8Path,
    toplevel: &'a Utf8Path,
    /// The file that holds most of the body.
    target: &'a Utf8Path,
    /// The part of the text that is edited, from its beginning.
    start: f64,
    inputs: Vec<Utf8PathBuf>,
}

impl Document<'_> {
    /// Changes one file, and returns how.
    fn edit(&self, step: usize, random: &mut Random) -> Result<&'static str> {
        let kind = KINDS[step % KINDS.len()];
        let done = match kind {
            "error" => self.insert_in_prose(random, "\\undefinedcommand ")?,
            "repair" => self.replace(self.target, b"\\undefinedcommand ", b"")?,
            "revert" => {
                self.revert()?;
                true
            }
            "letter" => self.insert_in_word(random)?,
            "math" => self.insert_in_prose(random, "$x_{1}+y^{2}=\\alpha$ ")?,
            "paragraph" => self.insert_before_prose(
                random,
                &format!(
                    "An inserted paragraph number {step} with enough words to fill more than one \
                     line of the page, so that later text moves down.\n\n"
                ),
            )?,
            "section" => self.insert_before_prose(
                random,
                &format!(
                    "\n\\section{{Inserted {step}}}\\label{{ins:{step}}}\nSee \
                     Section~\\ref{{ins:{step}}}.\n\n"
                ),
            )?,
            "footnote" => self.insert_in_prose(random, "\\footnote{An added remark.} ")?,
            "citation" => self.repeat_command(random, &["\\citep{", "\\citet{", "\\cite{"])?,
            "reference" => self.repeat_command(random, &["\\cref{", "\\eqref{", "\\ref{"])?,
            "figure size" => self.shrink_figure(random)?,
            "image" => self.exchange_images(random)?,
            "delete" => self.delete_prose(random)?,
            "bibliography" => self.edit_bibliography(random)?,
            "macro" => self.insert_in_preamble("\\newcommand{\\latexdgate}[1]{#1}\n")?,
            "layout" => self.insert_in_preamble("\\addtolength{\\textheight}{-12pt}\n")?,
            "package" => self.insert_in_preamble("\\usepackage{textcomp}\n")?,
            _ => false,
        };
        if done {
            return Ok(kind);
        }
        // Not every paper has every construct.
        if self.insert_in_prose(random, &format!("edited{step} "))? {
            return Ok("word");
        }
        let mut next = self.read(self.target)?;
        next.extend_from_slice(b"% trailing comment\n");
        fs::write(self.live.join(self.target), next)?;
        Ok("comment")
    }

    fn revert(&self) -> Result<()> {
        for path in &self.inputs {
            fs::copy(self.original.join(path), self.live.join(path))?;
        }
        Ok(())
    }

    fn read(&self, path: &Utf8Path) -> Result<Vec<u8>> {
        Ok(fs::read(self.live.join(path))?)
    }

    fn insert(&self, path: &Utf8Path, offset: usize, text: &[u8]) -> Result<bool> {
        let mut bytes = self.read(path)?;
        bytes.splice(offset..offset, text.iter().copied());
        fs::write(self.live.join(path), bytes)?;
        Ok(true)
    }

    fn replace(&self, path: &Utf8Path, from: &[u8], to: &[u8]) -> Result<bool> {
        let mut bytes = self.read(path)?;
        let Some(offset) = find(&bytes, from) else {
            return Ok(false);
        };
        bytes.splice(offset..offset + from.len(), to.iter().copied());
        fs::write(self.live.join(path), bytes)?;
        Ok(true)
    }

    fn prose(&self, random: &mut Random) -> Option<(usize, usize)> {
        let lines = body_lines(self.live, self.target)?;
        let count = (lines.len() as f64 * self.start).ceil() as usize;
        lines.get(random.below(count)).copied()
    }

    fn insert_before_prose(&self, random: &mut Random, text: &str) -> Result<bool> {
        match self.prose(random) {
            Some((start, _)) => self.insert(self.target, start, text.as_bytes()),
            None => Ok(false),
        }
    }

    /// Inserts `text` after the first word of a line.
    fn insert_in_prose(&self, random: &mut Random, text: &str) -> Result<bool> {
        let Some((start, end)) = self.prose(random) else {
            return Ok(false);
        };
        let line = &self.read(self.target)?[start..end];
        let word = line.iter().position(|byte| *byte == b' ').unwrap_or(0);
        self.insert(self.target, start + word + 1, text.as_bytes())
    }

    fn insert_in_word(&self, random: &mut Random) -> Result<bool> {
        let Some((start, _)) = self.prose(random) else {
            return Ok(false);
        };
        let letter = [b'a' + random.below(26) as u8];
        self.insert(self.target, start + 1, &letter)
    }

    fn delete_prose(&self, random: &mut Random) -> Result<bool> {
        let Some((start, end)) = self.prose(random) else {
            return Ok(false);
        };
        let mut bytes = self.read(self.target)?;
        bytes.drain(start..end);
        fs::write(self.live.join(self.target), bytes)?;
        Ok(true)
    }

    /// Copies a citation or reference of the document to another place.
    fn repeat_command(&self, random: &mut Random, commands: &[&str]) -> Result<bool> {
        let bytes = self.read(self.target)?;
        for command in commands {
            let found = find_all(&bytes, command.as_bytes());
            let Some(start) = found.get(random.below(found.len())) else {
                continue;
            };
            let rest = &bytes[*start..];
            let Some(end) = rest.iter().take(200).position(|byte| *byte == b'}') else {
                continue;
            };
            let copied = String::from_utf8_lossy(&rest[..=end]);
            return self.insert_in_prose(random, &format!("{copied} "));
        }
        Ok(false)
    }

    fn shrink_figure(&self, random: &mut Random) -> Result<bool> {
        let bytes = self.read(self.target)?;
        let found = find_all(&bytes, b"\\includegraphics[width=");
        match found.get(random.below(found.len())) {
            Some(start) => {
                let offset = start + b"\\includegraphics[width=".len();
                let value = &bytes[offset..];
                if value.starts_with(b"0.") {
                    self.insert(self.target, offset + 2, b"3")
                } else if value.starts_with(b".") {
                    self.insert(self.target, offset + 1, b"3")
                } else if value.starts_with(b"\\") {
                    self.insert(self.target, offset, b"0.7")
                } else {
                    self.insert(self.target, offset, b"1.")
                }
            }
            None => Ok(false),
        }
    }

    /// Saves one image of the document over another one.
    fn exchange_images(&self, random: &mut Random) -> Result<bool> {
        for extension in ["png", "pdf", "jpg", "eps"] {
            let images = self
                .inputs
                .iter()
                .filter(|path| path.extension() == Some(extension))
                .collect::<Vec<_>>();
            if images.len() < 2 {
                continue;
            }
            let first = random.below(images.len());
            let second = (first + 1 + random.below(images.len() - 1)) % images.len();
            fs::copy(
                self.live.join(images[first]),
                self.live.join(images[second]),
            )?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Changes a title in the database, or in a finished bibliography.
    fn edit_bibliography(&self, random: &mut Random) -> Result<bool> {
        for (extension, needle) in [
            ("bib", &b"title"[..]),
            ("bbl", b"\\newblock "),
            ("tex", b"\\newblock "),
        ] {
            for path in &self.inputs {
                if path.extension() != Some(extension) {
                    continue;
                }
                let bytes = self.read(path)?;
                let found = find_all(&bytes, needle);
                let Some(start) = found.get(random.below(found.len())) else {
                    continue;
                };
                let mut offset = start + needle.len();
                if extension == "bib" {
                    let opening = bytes[offset..]
                        .iter()
                        .take(12)
                        .position(|byte| matches!(byte, b'{' | b'"'));
                    let Some(opening) = opening else { continue };
                    offset += opening + 1;
                }
                return self.insert(path, offset, b"Revised ");
            }
        }
        Ok(false)
    }

    fn insert_in_preamble(&self, text: &str) -> Result<bool> {
        match find(&self.read(self.toplevel)?, b"\n\\begin{document}") {
            Some(offset) => self.insert(self.toplevel, offset + 1, text.as_bytes()),
            None => Ok(false),
        }
    }
}

fn find_all(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    haystack
        .windows(needle.len())
        .enumerate()
        .filter(|(_, window)| *window == needle)
        .map(|(offset, _)| offset)
        .collect()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// `other_program` tells that another program of the same engine has made one of them.
fn same_output(left: &BuildReport, right: &BuildReport, other_program: bool) -> Result<bool> {
    let read = |report: &BuildReport| -> Result<Option<Vec<u8>>> {
        let Some(pdf) = &report.pdf else {
            return Ok(None);
        };
        let mut bytes = fs::read(pdf)?;
        // `/ID [<..> <..>]` covers the time and the working directory. LuaTeX adds spaces.
        while let Some(start) = find(&bytes, b"/ID [<").or_else(|| find(&bytes, b"/ID [ <")) {
            let end = bytes[start..]
                .iter()
                .position(|byte| *byte == b']')
                .context("unterminated document ID")?;
            bytes.drain(start..=start + end);
        }
        // The version may be written in another way. Only the table of all objects is behind it.
        let banner =
            find(&bytes, b"/PTEX.FullBanner (").or_else(|| find(&bytes, b"/PTEX.Fullbanner ("));
        if other_program && let Some(start) = banner {
            bytes.truncate(start);
        }
        Ok(Some(bytes))
    };
    if read(left)? == read(right)? {
        return Ok(true);
    }
    // Packages for metadata write the version as well.
    Ok(other_program && objects(left)? == objects(right)?)
}

/// What a PDF consists of, without the names of the distributions in versions of pdfTeX.
fn objects(report: &BuildReport) -> Result<Vec<String>> {
    let Some(pdf) = &report.pdf else {
        return Ok(Vec::new());
    };
    let document = lopdf::Document::load(pdf)?;
    let mut objects = Vec::new();
    for (id, object) in &document.objects {
        let mut text = match object {
            lopdf::Object::Stream(stream) => {
                let kind = stream.dict.get(b"Type").and_then(lopdf::Object::as_name);
                if matches!(kind, Ok(b"XRef" | b"ObjStm")) {
                    continue;
                }
                let mut entries = stream.dict.clone();
                entries.remove(b"Length");
                format!("{entries:?} {}", stream.content.escape_ascii())
            }
            object => format!("{object:?}"),
        };
        for name in ["Web2C 2023", "TeX Live 2023/Debian"] {
            text = text.replace(name, "");
        }
        objects.push(format!("{id:?} {text}"));
    }
    Ok(objects)
}

fn page_contents(report: &BuildReport) -> Result<Vec<Vec<u8>>> {
    let Some(pdf) = &report.pdf else {
        return Ok(Vec::new());
    };
    let document = lopdf::Document::load(pdf)?;
    let pages = document.get_pages();
    Ok(pages
        .values()
        .map(|page| document.get_page_content(*page))
        .collect())
}

fn sources(root: &Utf8Path) -> Result<Vec<SourceFile>> {
    let mut files = Vec::new();
    let mut queue = vec![root.to_owned()];
    while let Some(directory) = queue.pop() {
        for entry in directory.read_dir_utf8()? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                queue.push(entry.path().to_owned());
            } else {
                files.push(SourceFile {
                    path: entry.path().strip_prefix(root)?.to_owned(),
                    source: entry.path().to_owned(),
                    hash: None,
                });
            }
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

/// Whether the file that arXiv adds to sources names `toplevel`. arXiv then compiles from the root.
fn names_toplevel(project: &Utf8Path, toplevel: &Utf8Path) -> bool {
    let manifest = fs::read(project.join("00README.json")).unwrap_or_default();
    let manifest = serde_json::from_slice::<serde_json::Value>(&manifest).unwrap_or_default();
    manifest["sources"].as_array().is_some_and(|sources| {
        sources
            .iter()
            .any(|source| source["usage"] == "toplevel" && source["filename"] == toplevel.as_str())
    })
}

fn copy_tree(from: &Utf8Path, to: &Utf8Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in from.read_dir_utf8()? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
