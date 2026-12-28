//! Decides after a run of TeX whether a bibliography has to be made (again).

use std::sync::Arc;

use crate::{FileKind, Output, Read, chars};

/// What to do with the `.bbl` file of one `.aux` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    /// Call [`crate::run`], then run TeX again if the `.bbl` file is a new one.
    Run,
    /// The last run had the same input.
    Nothing,
    /// These styles or databases are missing. If the document came with a `.bbl` file,
    /// that one is better than what [`crate::run`] can make from the rest.
    Missing(Vec<String>),
}

/// The names of the `.aux` files that get a `.bbl` file of their own. `job` is the main
/// file, and `written` are the names of all files that TeX wrote.
///
/// Most documents have one bibliography, even if `\include` puts its data into another
/// file. Packages such as `chapterbib`, `multibib` and `bibunits` have several.
pub fn aux_files(job: &str, written: &[&str], read: &mut Read<'_>) -> Vec<String> {
    let mut tree: Vec<String> = vec![job.to_owned()];
    let mut at = 0;
    while at < tree.len() {
        let data = read(&tree[at], FileKind::Aux).unwrap_or_default();
        for name in arguments(&data, b"\\@input") {
            let name = String::from_utf8_lossy(name).into_owned();
            if !tree.contains(&name) {
                tree.push(name);
            }
        }
        at += 1;
    }
    let mut has_data = |name: &str| {
        let data = read(name, FileKind::Aux).unwrap_or_default();
        arguments(&data, b"\\bibdata").next().is_some()
    };
    let mut result: Vec<String> = tree.iter().filter(|name| has_data(name)).cloned().collect();
    if result.len() == 1 {
        result = vec![job.to_owned()];
    }
    for &name in written {
        if name.ends_with(".aux") && !tree.iter().any(|known| known == name) && has_data(name) {
            result.push(name.to_owned());
        }
    }
    result
}

/// Decides for one of the [`aux_files`]. `last` is what [`crate::run`] gave for it before,
/// and `read` gives the files as they are now.
pub fn need(aux: &str, last: Option<&Output>, read: &mut Read<'_>) -> Need {
    if let Some(last) = last
        && is_current(last, read)
    {
        return Need::Nothing;
    }
    let missing = missing_files(aux, read);
    match missing.is_empty() {
        true => Need::Run,
        false => Need::Missing(missing),
    }
}

/// True if another run would give the same `.bbl` file.
fn is_current(last: &Output, read: &mut Read<'_>) -> bool {
    !last.reads.is_empty()
        && last.reads.iter().all(
            |record| match (&record.data, read(&record.name, record.kind)) {
                (None, None) => true,
                (Some(old), Some(new)) => {
                    Arc::ptr_eq(old, &new)
                        || old == &new
                        || record.kind == FileKind::Aux && requests(old) == requests(&new)
                }
                _ => false,
            },
        )
}

/// The lines of an `.aux` file that BibTeX reads. The second citation of the same keys
/// changes nothing, and the other lines are the business of LaTeX.
fn requests(aux: &[u8]) -> Vec<&[u8]> {
    let mut result: Vec<&[u8]> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in lines(aux) {
        let is_citation = line.starts_with(b"\\citation{");
        let is_other = [&b"\\bibdata{"[..], b"\\bibstyle{", b"\\@input{"]
            .iter()
            .any(|start| line.starts_with(start));
        if is_other || is_citation && seen.insert(line) {
            result.push(line);
        }
    }
    result
}

fn lines(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(|byte| b"\r\n".contains(byte))
        .map(chars::trim_end)
}

/// The text between the braces of all commands `name{...}`.
fn arguments<'a>(aux: &'a [u8], name: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
    lines(aux).filter_map(move |line| {
        let rest = line.strip_prefix(name)?.strip_prefix(b"{")?;
        rest.strip_suffix(b"}")
    })
}

/// The style and the databases that `read` does not find.
fn missing_files(aux: &str, read: &mut Read<'_>) -> Vec<String> {
    let mut found = crate::files::Files::new(read);
    let mut report = crate::report::Report::new(usize::MAX);
    // This reads the `.aux` files and opens all others.
    let _ = crate::auxfile::read(aux, &mut found, &mut report);
    let (mut styles, others): (Vec<_>, Vec<_>) = found
        .reads
        .into_iter()
        .partition(|record| record.kind == FileKind::Bst);
    // A style has two possible names. The first one is the usual one.
    match styles.iter().any(|record| record.data.is_some()) {
        true => styles.clear(),
        false => styles.truncate(1),
    }
    let missing = styles.into_iter().chain(others);
    missing
        .filter(|record| record.data.is_none())
        .map(|record| record.name)
        .collect()
}

/// True if the document uses the program Biber and not BibTeX: then `biblatex` writes a
/// `.bcf` file, and there is nothing for BibTeX in the `.aux` files.
pub fn uses_biber(written: &[&str]) -> bool {
    written.iter().any(|name| name.ends_with(".bcf"))
}
