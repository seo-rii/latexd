//! Keeps pictures that take long, so that a draft can show the pages behind them.
//!
//! The final document is always typeset completely. While that takes its time, a second run shows
//! the pictures of an earlier revision instead of drawing them again. See `tex/pictures.tex`.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt::Write as _,
    fs,
    time::Duration,
};

use anyhow::{Context, Result};
use camino::{Utf8Path, Utf8PathBuf};

use crate::{
    handles::Places,
    mirror::{FileMap, FileVersion},
    platform::{to_guest, without_drive},
    session::{ReadLog, SlowLine},
};

const CODE: &str = include_str!("../tex/pictures.tex");
/// Pictures that take less are typeset in every draft.
const LEAST_MS: u32 = 10;
/// Less than this is not worth a run.
pub const WORTHWHILE: Duration = Duration::from_millis(400);
/// Each recording leaves one file.
const MAX_FILES: usize = 12;

/// Environments that `tex/pictures.tex` knows.
const ENVIRONMENTS: [&str; 5] = ["tikzpicture", "tikzcd", "circuitikz", "quantikz", "forest"];
/// Environments that do not collect their contents and can contain any command.
const ORDINARY: [&[u8]; 21] = [
    b"document",
    b"abstract",
    b"figure",
    b"table",
    b"wrapfigure",
    b"wraptable",
    b"subfigure",
    b"minipage",
    b"center",
    b"flushleft",
    b"flushright",
    b"itemize",
    b"enumerate",
    b"description",
    b"quote",
    b"quotation",
    b"small",
    b"footnotesize",
    b"appendix",
    b"appendices",
    b"multicols",
];
const VERBATIM: [&[u8]; 6] = [
    b"verbatim",
    b"Verbatim",
    b"lstlisting",
    b"minted",
    b"comment",
    b"filecontents",
];
/// Commands that may change pictures elsewhere.
const SETTINGS: [&str; 11] = [
    "def", "edef", "gdef", "xdef", "let", "global", "csname", "catcode", "input", "include",
    "colorlet",
];
/// How the names of others begin.
const SETTING_FAMILIES: [&str; 13] = [
    "tikz", "pgf", "usetikz", "usepgf", "set", "define", "new", "renew", "provide", "Declare",
    "New", "Renew", "Provide",
];
/// Commands of the text with such a name.
const ORDINARY_COMMANDS: [&str; 4] = ["tikz", "newline", "newpage", "newblock"];

/// A picture as a page of an earlier recording.
#[derive(Debug, Clone)]
struct Picture {
    file: Utf8PathBuf,
    page: u32,
    /// Width, height and depth.
    size: [String; 3],
    spent: Duration,
}

#[derive(Default)]
pub struct Pictures {
    stored: HashMap<String, Picture>,
    files: VecDeque<Utf8PathBuf>,
    /// What had been read when the document began. All pictures depend on it.
    preamble: Option<ReadLog>,
    /// Places that took long, and that a recording has seen.
    seen: HashSet<blake3::Hash>,
}

impl Pictures {
    pub fn forget(&mut self) {
        for file in self.files.drain(..) {
            let _ = fs::remove_file(file);
        }
        *self = Self::default();
    }

    /// Time that a run does not need which shows all pictures once.
    pub fn saved(&self) -> Duration {
        self.stored.values().map(|picture| picture.spent).sum()
    }

    /// Whether what was read before the document began is still the same.
    pub fn hold(&self, files: &FileMap) -> bool {
        self.preamble
            .as_ref()
            .is_none_or(|log| log.mismatches(files).is_empty())
    }

    /// Whether the pictures may differ after somebody has edited the files `changed`.
    pub fn depend_on<'a>(
        &self,
        changed: impl IntoIterator<Item = &'a Utf8PathBuf>,
        before: &FileMap,
        after: &FileMap,
    ) -> bool {
        !self.hold(after)
            || changed.into_iter().any(|path| {
                if !is_text(path) {
                    return true;
                }
                match (before.get(path), after.get(path)) {
                    (Some(before), Some(after)) => {
                        changes_settings(before, after) || changes_settings(after, before)
                    }
                    _ => false,
                }
            })
    }

    /// Places that took long since `begin`, when the document began, if a new recording may find
    /// pictures there.
    pub fn unseen(
        &self,
        lines: &[SlowLine],
        begin: Duration,
        files: &FileMap,
        inputs: &ReadLog,
    ) -> Option<Vec<blake3::Hash>> {
        let mut places = Vec::new();
        let mut spent = Duration::ZERO;
        for line in lines.iter().filter(|line| line.start >= begin) {
            let Some(bytes) = files.get(&line.path).and_then(|file| file.bytes.as_deref()) else {
                continue;
            };
            let place = blake3::hash(place(&bytes[..line.end.min(bytes.len())]));
            if !self.seen.contains(&place) {
                spent += line.spent;
            }
            places.push(place);
        }
        let draws = || {
            inputs.project_inputs().any(|path| {
                files
                    .get(path)
                    .and_then(|file| file.bytes.as_deref())
                    .is_some_and(|bytes| contains(bytes, b"tikz") || contains(bytes, b"{forest}"))
            })
        };
        (spent >= WORTHWHILE && draws()).then_some(places)
    }

    /// Writes the code for a run that records the pictures which are not known yet.
    pub fn code_to_record(&self, target: &Utf8Path) -> Result<()> {
        self.write_code(target, &format!("\\latexd@recording{{0}}{{{LEAST_MS}}}\n"))
    }

    /// Writes the code for a run that shows them.
    pub fn code_to_show(&self, target: &Utf8Path) -> Result<()> {
        self.write_code(target, "")
    }

    fn write_code(&self, target: &Utf8Path, setup: &str) -> Result<()> {
        // From here on, spaces and other characters in a path stand for themselves.
        let mut code = format!("{CODE}{setup}");
        for character in b" ~#%&^_$" {
            let category = if *character == b' ' { 10 } else { 12 };
            let _ = write!(code, "\\catcode{character}={category}\\relax");
        }
        code.push('\n');
        for file in &self.files {
            // xdvipdfmx reads it, too.
            let _ = writeln!(code, "\\latexd@pdf{{{}}}", without_drive(file));
            for (key, picture) in &self.stored {
                if picture.file == *file {
                    let [width, height, depth] = &picture.size;
                    let page = picture.page;
                    let _ = writeln!(
                        code,
                        "\\latexd@stored{{{key}}}{{{page}}}{{{width}}}{{{height}}}{{{depth}}}"
                    );
                }
            }
        }
        code.push_str("\\latexd@install\n");
        fs::write(target, code).with_context(|| format!("failed to write {target}"))
    }

    /// Takes in what a run has recorded into `document`, the pages of its pictures.
    pub fn add(
        &mut self,
        document: Option<Utf8PathBuf>,
        transcript: &[u8],
        places: Vec<blake3::Hash>,
        preamble: ReadLog,
    ) {
        self.seen.extend(places);
        self.preamble.get_or_insert(preamble);
        let Some(document) = document else {
            return;
        };
        let known = self.stored.len();
        for line in notes(transcript) {
            if let Some((key, picture)) = parse(line, &document) {
                self.stored.insert(key, picture);
            }
        }
        if self.stored.len() == known {
            let _ = fs::remove_file(document);
            return;
        }
        self.files.push_back(document);
        if self.files.len() > MAX_FILES
            && let Some(oldest) = self.files.pop_front()
        {
            self.stored.retain(|_, picture| picture.file != oldest);
            let _ = fs::remove_file(oldest);
            // The document may still have them, and is then recorded again.
            self.seen.clear();
        }
    }
}

/// The line that lets a run read `code` once, as soon as the document has begun.
pub fn line_to_read(code: &Utf8Path) -> Option<String> {
    let path = to_guest(code);
    let ordinary = |character: char| !matches!(character, '%' | '#' | '\\' | '{' | '}' | '"');
    path.chars().all(ordinary).then(|| {
        format!(
            "\\ifcsname AddToHook\\endcsname\\AddToHook{{begindocument/end}}{{\
             \\ifcsname latexd@log\\endcsname\\else\\csname @@input\\endcsname\
             \\detokenize{{\"{path}\"}}\\relax\\fi}}\\fi%\n"
        )
    })
}

/// Where a run may read that line first, if it continues after `log`: neither in an argument nor
/// where a table, a formula or a picture is made.
pub fn places_to_read(log: &ReadLog, files: &FileMap) -> Places {
    let mut within = Vec::new();
    let mut between = Vec::new();
    for (path, read) in log.unfinished_inputs() {
        let Some(bytes) = files.get(path).and_then(|file| file.bytes.as_deref()) else {
            continue;
        };
        if is_text(path)
            && let Some(offset) = first_place(bytes, read)
        {
            let list = if offset == read {
                &mut between
            } else {
                &mut within
            };
            list.push((path.to_owned(), offset));
        }
    }
    // If one input is in the middle of something, those that it has read are too.
    if within.is_empty() { between } else { within }
}

/// The first beginning of a line after `read` bytes that is not inside of anything special.
fn first_place(text: &[u8], read: usize) -> Option<usize> {
    let mut depth = 0_usize;
    let mut special = Vec::new();
    let mut at = 0;
    loop {
        let begins_line = at == 0 || text[at - 1] == b'\n';
        if at >= read && begins_line && depth == 0 && special.is_empty() {
            return Some(at);
        }
        let rest = text.get(at..).filter(|rest| !rest.is_empty())?;
        let line = || rest.iter().position(|byte| *byte == b'\n');
        at += match rest[0] {
            // A comment takes the end of its line with it.
            b'%' => line().map_or(rest.len(), |end| end + 1),
            b'{' => {
                depth += 1;
                1
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                1
            }
            b'\\' if depth > 0 => 2,
            b'\\' => {
                if let Some(name) = argument(rest, b"\\begin{") {
                    let skipped = b"\\begin{}".len() + name.len();
                    let verbatim = VERBATIM.iter().any(|verbatim| name.starts_with(verbatim));
                    if verbatim {
                        let end = [b"\\end{", name, b"}"].concat();
                        let length = rest.windows(end.len()).position(|part| part == end)?;
                        length + end.len()
                    } else {
                        if !ORDINARY.contains(&name.strip_suffix(b"*").unwrap_or(name)) {
                            special.push(name);
                        }
                        skipped
                    }
                } else if let Some(name) = argument(rest, b"\\end{") {
                    if special.last() == Some(&name) {
                        special.pop();
                    }
                    b"\\end{}".len() + name.len()
                } else if let Some(rest) = rest.strip_prefix(b"\\verb")
                    && let Some(delimiter) = rest.first()
                    && !delimiter.is_ascii_alphabetic()
                {
                    let end = rest[1..].iter().position(|byte| byte == delimiter);
                    end.map_or(1, |end| b"\\verb".len() + end + 2)
                } else {
                    2
                }
            }
            _ => 1,
        };
    }
}

fn argument<'a>(text: &'a [u8], command: &[u8]) -> Option<&'a [u8]> {
    let name = text.strip_prefix(command)?;
    let end = name
        .iter()
        .position(|byte| !byte.is_ascii_alphanumeric() && *byte != b'*')?;
    (name[end] == b'}').then(|| &name[..end])
}

/// Whether a run has read the code and could use it.
pub fn installed(transcript: &[u8]) -> bool {
    notes(transcript).any(|note| note == b"installed")
}

fn notes(transcript: &[u8]) -> impl Iterator<Item = &[u8]> {
    transcript
        .split(|byte| *byte == b'\n')
        .filter_map(|line| line.trim_ascii_end().strip_prefix(b"latexd-picture:"))
}

fn parse(note: &[u8], file: &Utf8Path) -> Option<(String, Picture)> {
    let mut fields = std::str::from_utf8(note).ok()?.split(':');
    let mut next = || fields.next().map(str::to_owned);
    let key = next()?;
    let page = next()?.parse().ok()?;
    let size = [next()?, next()?, next()?];
    let spent = Duration::from_millis(next()?.parse().ok()?);
    let is_length = |length: &String| {
        length
            .strip_suffix("pt")
            .is_some_and(|number| number.parse::<f64>().is_ok())
    };
    let valid = key.len() == 32
        && key.bytes().all(|byte| byte.is_ascii_hexdigit())
        && size.iter().all(is_length);
    let file = file.to_owned();
    valid.then_some((
        key,
        Picture {
            file,
            page,
            size,
            spent,
        },
    ))
}

fn is_text(path: &Utf8Path) -> bool {
    path.extension().is_some_and(|extension| {
        ["tex", "ltx", "tikz", "pgf", "bib", "bbl"]
            .iter()
            .any(|text| extension.eq_ignore_ascii_case(text))
    })
}

/// Whether the lines of `after` that differ from `before` may set something for later pictures.
fn changes_settings(before: &FileVersion, after: &FileVersion) -> bool {
    let (Some(start), Some(end), Some(bytes)) = (
        before.first_difference(after),
        before.last_difference(after),
        after.bytes.as_deref(),
    ) else {
        return before != after;
    };
    let start = bytes[..start].iter().rposition(|byte| *byte == b'\n');
    let start = start.map_or(0, |end| end + 1);
    let end = end.max(start);
    let rest = bytes[end..].iter().position(|byte| *byte == b'\n');
    let changed = &bytes[start..rest.map_or(bytes.len(), |length| end + length)];
    changed.split(|byte| *byte == b'\\').skip(1).any(|rest| {
        let end = rest.iter().position(|byte| !byte.is_ascii_alphabetic());
        let name = std::str::from_utf8(&rest[..end.unwrap_or(rest.len())]).unwrap_or_default();
        SETTINGS.contains(&name)
            || (!ORDINARY_COMMANDS.contains(&name)
                && SETTING_FAMILIES
                    .iter()
                    .any(|family| name.starts_with(family)))
    })
}

/// The part of the text before a slow place that tells it from others: the picture that ends
/// there, or else the last line.
fn place(text: &[u8]) -> &[u8] {
    let line = text.trim_ascii_end();
    let line = line.iter().rposition(|byte| *byte == b'\n');
    let line = line.map_or(0, |end| end + 1);
    let last = |needle: &str| {
        let needle = needle.as_bytes();
        text.windows(needle.len())
            .rposition(|window| window == needle)
    };
    let picture = ENVIRONMENTS
        .iter()
        .filter_map(|name| {
            let start = last(&format!("\\begin{{{name}}}"))?;
            let closed =
                last(&format!("\\end{{{name}}}")).is_some_and(|end| start < end && end < line);
            (!closed).then_some(start)
        })
        .min();
    &text[picture.unwrap_or(line)..]
}

fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_is_read_between_the_parts_of_the_text() {
        let place = |text: &str, after: &str| {
            let read = text.find(after).unwrap() + after.len();
            first_place(text.as_bytes(), read).map(|place| text[place..].to_owned())
        };
        let text = "\\begin{document}\nOne\n\\begin{figure}\n\\begin{tikzpicture}\n\
                    \\draw;\n\\end{tikzpicture}\n\\end{figure}\nTwo\n";
        assert!(place(text, "One\n").unwrap().starts_with("\\begin{figure}"));
        assert!(place(text, "{figure}\n").unwrap().starts_with("\\begin{t"));
        // Not in the picture, but right after it.
        assert_eq!(place(text, "\\draw;\n").unwrap(), "\\end{figure}\nTwo\n");
        assert_eq!(place(text, "\\end{figure}\nTwo\n").unwrap(), "");

        let argument = "\\newcommand\\one{% {\n  a \\{\n}\n% }\nb\n";
        assert_eq!(place(argument, "one{% {\n").unwrap(), "% }\nb\n");
        let verbatim = "\\begin{verbatim}\n\\begin{tabular} }\n\\end{verbatim}\n\\verb|{|\nb\n";
        assert_eq!(place(verbatim, "verbatim}\n").unwrap(), "\\verb|{|\nb\n");
        assert_eq!(place(verbatim, "|{|\n").unwrap(), "b\n");
        assert_eq!(place("\\begin{align*}\na\n", "a\n"), None);
    }

    #[test]
    fn a_slow_place_is_known_by_its_picture() {
        let text = |colour: &str| {
            format!("One\n\\begin{{tikzpicture}}\n\\draw[{colour}];\n\\end{{tikzpicture}}\n")
        };
        let (red, blue) = (text("red"), text("blue"));
        assert!(place(red.as_bytes()).starts_with(b"\\begin{tikzpicture}"));
        assert_ne!(place(red.as_bytes()), place(blue.as_bytes()));
        // What stands before a picture does not matter, nor does the picture before a line.
        assert_eq!(
            place(format!("Two\n{red}").as_bytes()),
            place(red.as_bytes())
        );
        assert_eq!(place(format!("{red}\\more\n").as_bytes()), b"\\more\n");
    }

    #[test]
    fn some_edits_may_change_other_pictures() {
        let changes = |before: &str, after: &str| {
            let text = |line: &str| format!("\\tikzset{{x=1}}\n{line}\n\\newcommand\\a{{b}}\n");
            let [before, after] =
                [before, after].map(|line| FileVersion::new(text(line).into_bytes()));
            changes_settings(&before, &after) || changes_settings(&after, &before)
        };
        assert!(changes("\\tikzset{y=1}", "\\tikzset{y=2}"));
        assert!(changes("\\def\\c{1}", ""));
        assert!(changes("a", "a\n\\definecolor{c}{gray}{1}"));
        assert!(!changes("a", "b \\emph{c} $\\subset \\mathcal{A}$"));
        assert!(!changes("\\draw (0,0);", "\\draw (0,1);\n\\newpage"));
    }
}
