//! Edits a real project repeatedly and compares every incremental build with an
//! independent clean build. The PDFs must be identical apart from the document
//! ID, which hashes the working directory.
//!
//! Usage: differential <project> <toplevel> <pdflatex|xelatex|lualatex|latex> <edits> [seed]
//! Prints one JSON object. The project itself is only read.

use std::{fs, time::Instant};

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use tex_native_session::{
    BuildReport, Cancel, DocumentBuilder, DocumentConfig, EngineKind, SourceFile,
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

    let scratch = tempfile::tempdir()?;
    let base = Utf8Path::from_path(scratch.path()).context("temporary path is not UTF-8")?;
    let live = base.join("project");
    copy_tree(&project, &live)?;
    let configuration = |name: &str| {
        let mut config = DocumentConfig::new(base.join(name), engine, toplevel.clone());
        config.epoch = Some(1_700_000_000);
        config
    };
    let mut builder = DocumentBuilder::new(configuration("live"))?;
    let start = Instant::now();
    let cold = builder.build(&sources(&live)?, &Cancel::default())?;
    let cold_ms = elapsed(start);
    let mut steps = Vec::new();
    let mut matched = 0;

    // Edit the file that holds most of the body.
    let target = cold
        .inputs
        .iter()
        .filter(|path| path.extension() == Some("tex"))
        .filter_map(|path| Some((body_lines(&live, path)?, path.clone())))
        .max_by_key(|(lines, _)| lines.len());
    if let Some((_, target)) = target
        && cold.pdf.is_some()
    {
        let original = fs::read(live.join(&target))?;
        for step in 0..edits {
            let (kind, content) = edit(&live, &target, &original, step, &mut random)?;
            fs::write(live.join(&target), content)?;
            let inputs = sources(&live)?;
            let start = Instant::now();
            let report = builder.build(&inputs, &Cancel::default())?;
            let wall_ms = elapsed(start);
            let start = Instant::now();
            let clean =
                DocumentBuilder::new(configuration("clean"))?.build(&inputs, &Cancel::default())?;
            let clean_ms = elapsed(start);
            let same = same_output(&report, &clean)?;
            matched += usize::from(same);
            if !same && let Some(directory) = std::env::var_os("DIFFERENTIAL_KEEP") {
                let directory = std::path::PathBuf::from(directory);
                for (name, report) in [("live", &report), ("clean", &clean)] {
                    if let Some(pdf) = &report.pdf {
                        fs::copy(pdf, directory.join(format!("{step}-{name}.pdf")))?;
                    }
                }
                fs::copy(live.join(&target), directory.join(format!("{step}.tex")))?;
            }
            steps.push(serde_json::json!({
                "kind": kind, "same": same, "wall_ms": wall_ms, "clean_ms": clean_ms,
                "passes": report.passes, "tools": report.tools,
                "clean_passes": clean.passes.len(), "errors": report.has_errors(),
                "converged": report.converged, "clean_converged": clean.converged,
                "checkpoints": builder.checkpoint_count(),
            }));
        }
    }
    println!(
        "{}",
        serde_json::json!({
            "pdf": cold.pdf.is_some(), "cold_ms": cold_ms, "cold_passes": cold.passes,
            "cold_tools": cold.tools, "converged": cold.converged, "errors": cold.has_errors(),
            "messages": cold.messages.iter().take(3).collect::<Vec<_>>(),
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

/// Lines of ordinary prose, as (start, end) byte ranges.
fn body_lines(root: &Utf8Path, path: &Utf8Path) -> Option<Vec<(usize, usize)>> {
    let bytes = fs::read(root.join(path)).ok()?;
    let start = find(&bytes, b"\\begin{document}").unwrap_or(0);
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        let prose = line.len() > 60
            && line[0].is_ascii_alphabetic()
            && !line.contains(&b'\\')
            && !line.contains(&b'$')
            && !line.contains(&b'%')
            && !line.contains(&b'&')
            && !line.contains(&b'{');
        if prose && offset >= start {
            lines.push((offset, offset + line.len()));
        }
        offset += line.len();
    }
    Some(lines)
}

/// Produces the next revision of `target` from its original bytes.
fn edit(
    root: &Utf8Path,
    target: &Utf8Path,
    original: &[u8],
    step: usize,
    random: &mut Random,
) -> Result<(&'static str, Vec<u8>)> {
    let current = fs::read(root.join(target))?;
    let lines = body_lines(root, target).unwrap_or_default();
    if lines.is_empty() {
        let mut next = current;
        next.extend_from_slice(b"% trailing comment\n");
        return Ok(("comment", next));
    }
    let (start, end) = lines[random.below(lines.len())];
    let insert = |offset: usize, text: &str| {
        let mut next = current[..offset].to_vec();
        next.extend_from_slice(text.as_bytes());
        next.extend_from_slice(&current[offset..]);
        next
    };
    let space = current[start..end]
        .iter()
        .position(|byte| *byte == b' ')
        .map_or(start, |position| start + position + 1);
    Ok(match step % 8 {
        0 | 1 => ("word", insert(space, &format!("edited{step} "))),
        2 => ("math", insert(space, "$x_{1}+y^{2}=\\alpha$ ")),
        3 => (
            "paragraph",
            insert(
                start,
                &format!(
                    "An inserted paragraph number {step} with enough words to fill more \
                     than one line of the page, so that later text moves down.\n\n"
                ),
            ),
        ),
        4 => (
            "section",
            insert(
                start,
                &format!(
                    "\n\\section{{Inserted {step}}}\\label{{ins:{step}}}\nSee Section~\\ref{{ins:{step}}}.\n\n"
                ),
            ),
        ),
        5 => ("error", insert(space, "\\undefinedcommand ")),
        6 => {
            let needle = b"\\undefinedcommand ";
            let mut next = current.clone();
            if let Some(position) = find(&next, needle) {
                next.drain(position..position + needle.len());
            }
            ("repair", next)
        }
        _ => ("revert", original.to_vec()),
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn same_output(left: &BuildReport, right: &BuildReport) -> Result<bool> {
    let read = |report: &BuildReport| -> Result<Option<Vec<u8>>> {
        let Some(pdf) = &report.pdf else {
            return Ok(None);
        };
        let mut bytes = fs::read(pdf)?;
        // `/ID [<..> <..>]` covers the time and the working directory.
        while let Some(start) = find(&bytes, b"/ID [<") {
            let end = bytes[start..]
                .iter()
                .position(|byte| *byte == b']')
                .context("unterminated document ID")?;
            bytes.drain(start..=start + end);
        }
        Ok(Some(bytes))
    };
    Ok(read(left)? == read(right)?)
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
