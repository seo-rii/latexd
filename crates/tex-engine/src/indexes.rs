//! Indexes requested by the files that TeX actually wrote. The result is
//! an in-memory input of the next pass, like a bibliography.

use std::collections::BTreeMap;
use std::sync::Arc;

use tex_index::{FileKind as Kind, Files, Message, Options, Output, Severity};

use crate::bibliography::Change;
use crate::host::{FileKind, Host, HostFile, plain_name};

type Written = BTreeMap<String, Arc<[u8]>>;

#[derive(Default)]
pub(crate) struct Indexes {
    /// By the name read by TeX, e.g. "main.ind".
    made: BTreeMap<String, Made>,
}

struct Made {
    files: Files,
    options: Options,
    result: Output,
    project_style: Option<String>,
    written_style: bool,
}

struct Job<'a> {
    inputs: Vec<&'a str>,
    transcript: String,
    options: Options,
}

fn relative(name: &str) -> bool {
    !name.contains(['\\', ':', '\0', '\n', '\r'])
        && !name.split('/').any(|part| part == ".." || part.is_empty())
}

/// Literal control sequences and braced arguments in the .aux file.
fn argument(text: &str) -> Option<(&str, &str)> {
    text.trim_start().strip_prefix('{')?.split_once('}')
}

fn extension(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn glossaries<'a>(
    jobs: &mut BTreeMap<String, Job<'a>>,
    written: &'a Written,
    stem: &str,
    aux: &[u8],
) {
    let mut style = None;
    let mut letters = false;
    let mut kinds = Vec::new();
    for line in aux.split(|&b| b == b'\n') {
        let line = line.trim_ascii();
        if !line.starts_with(br"\@") {
            continue;
        }
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        if let Some((name, _)) = line.strip_prefix(r"\@istfilename").and_then(argument) {
            style = Some(name);
        } else if let Some((order, _)) = line.strip_prefix(r"\@glsorder").and_then(argument) {
            letters = order == "letter";
        } else if let Some((_, rest)) = line.strip_prefix(r"\@newglossary").and_then(argument)
            && let Some((log, rest)) = argument(rest)
            && let Some((out, rest)) = argument(rest)
            && let Some((input, _)) = argument(rest)
            && [log, out, input].into_iter().all(extension)
            && !matches!(out, "tex" | "cls" | "sty" | "aux" | "bib" | "bbl" | "bst")
        {
            kinds.push((log, out, input));
        }
    }
    let Some(style) = style else { return };
    // The same .glo extension in ltxdoc has a different style.
    jobs.remove(&format!("{stem}.gls"));
    if !kinds.iter().any(|(_, _, input)| *input == "glo") {
        kinds.push(("glg", "gls", "glo"));
    }
    for (log, out, input) in kinds {
        let file = format!("{stem}.{input}");
        if let Some((name, _)) = written
            .get_key_value(&file)
            .or_else(|| written.get_key_value(&format!("./{file}")))
        {
            jobs.insert(
                format!("{stem}.{out}"),
                Job {
                    inputs: vec![name],
                    transcript: format!("{stem}.{log}"),
                    options: Options {
                        style: Some(style.to_owned()),
                        letters,
                        ..Options::default()
                    },
                },
            );
        }
    }
}

/// A quoted argument is one literal word. Do not interpret escapes,
/// substitutions, redirections or further commands.
fn package_command(mut text: &str) -> Option<tex_index::Command> {
    if text.contains(['\\', '$', '`', '|', '&', ';', '<', '>', '(', ')', '\0']) {
        return None;
    }
    let mut words = Vec::new();
    loop {
        text = text.trim_ascii_start();
        let Some(first) = text.chars().next() else {
            break;
        };
        let word;
        if matches!(first, '"' | '\'') {
            (word, text) = text[1..].split_once(first)?;
            if !text.is_empty() && !text.as_bytes()[0].is_ascii_whitespace() {
                return None;
            }
        } else {
            (word, text) = text.split_at(text.find([' ', '\t']).unwrap_or(text.len()));
            if word.contains(['"', '\'']) {
                return None;
            }
        }
        if word.is_empty() || word == "-" {
            return None;
        }
        words.push(word);
    }
    let parsed = tex_index::Command::parse(words).ok()?;
    (!parsed.stdin).then_some(parsed)
}

fn package_stem<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    let stem = plain_name(name).strip_suffix(suffix)?;
    (relative(stem) && !stem.split('/').any(|part| part == ".")).then_some(stem)
}

/// Only use the .idx files that TeX wrote and that still have their own
/// automatic jobs. Validate the entire request before replacing any job.
fn package_job<'a>(
    jobs: &BTreeMap<String, Job<'a>>,
    written: &Written,
    command: &str,
) -> Option<(String, Job<'a>)> {
    let parsed = package_command(command)?;
    let mut inputs = Vec::new();
    for index in &parsed.inputs {
        let stem = package_stem(index, ".idx")?;
        let job = jobs.get(&format!("{stem}.ind"))?;
        let [input] = job.inputs.as_slice() else {
            return None;
        };
        if plain_name(input) != plain_name(index) || inputs.contains(input) {
            return None;
        }
        inputs.push(*input);
    }
    let stem = package_stem(inputs.first()?, ".idx")?;
    let default = format!("{stem}.ind");
    let output = parsed.output.as_deref().unwrap_or(&default);
    package_stem(output, ".ind")?;
    let output = plain_name(output);
    if output != default && jobs.contains_key(output)
        || written.contains_key(output)
        || written.contains_key(&format!("./{output}"))
    {
        return None;
    }
    let transcript = parsed.transcript.unwrap_or_else(|| format!("{stem}.ilg"));
    package_stem(&transcript, ".ilg")?;
    let job = Job {
        inputs,
        transcript,
        options: parsed.options,
    };
    Some((output.to_owned(), job))
}

/// Read imakeidx reminders and refused attempts at \write18. Nothing is executed.
fn commands(jobs: &mut BTreeMap<String, Job<'_>>, written: &Written, log: &[u8]) {
    for line in log.split(|&b| b == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let Some((command, _)) = line
            .strip_prefix("runsystem(makeindex ")
            .and_then(|rest| rest.split_once(")...disabled."))
            .or_else(|| {
                line.strip_prefix("(imakeidx)")?
                    .trim_start()
                    .strip_prefix("`makeindex ")?
                    .rsplit_once('\'')
            })
        else {
            continue;
        };
        let Some((output, job)) = package_job(jobs, written, command) else {
            continue;
        };
        for name in &job.inputs {
            if let Some(stem) = plain_name(name).strip_suffix(".idx") {
                jobs.remove(&format!("{stem}.ind"));
            }
        }
        jobs.insert(output, job);
    }
}

fn requested<'a>(asked: &[&str], written: &'a Written, log: &[u8]) -> BTreeMap<String, Job<'a>> {
    let mut jobs = BTreeMap::new();
    let mut has_idx = false;
    for name in written.keys() {
        let Some((stem, extension)) = plain_name(name).rsplit_once('.') else {
            continue;
        };
        let (out, transcript, style) = match extension {
            "idx" => {
                has_idx = true;
                let ltxdoc = asked
                    .iter()
                    .any(|file| file.rsplit('/').next() == Some("ltxdoc.cls"));
                ("ind", "ilg", ltxdoc.then_some("gind.ist"))
            }
            "nlo" => ("nls", "nlg", Some("nomencl.ist")),
            "glo" => ("gls", "glg", Some("gglo.ist")),
            _ => continue,
        };
        jobs.insert(
            format!("{stem}.{out}"),
            Job {
                inputs: vec![name],
                transcript: format!("{stem}.{transcript}"),
                options: Options {
                    style: style.map(str::to_owned),
                    ..Options::default()
                },
            },
        );
    }
    for (name, data) in written {
        if let Some(stem) = plain_name(name).strip_suffix(".aux") {
            glossaries(&mut jobs, written, stem, data);
        }
    }
    if has_idx {
        commands(&mut jobs, written, log);
    }
    jobs.retain(|name, _| relative(name) && !written.contains_key(name));
    jobs
}

impl Indexes {
    pub fn update(
        &mut self,
        asked: &[&str],
        written: &Written,
        log: &[u8],
        host: &mut dyn Host,
    ) -> Vec<Change> {
        let jobs = requested(asked, written, log);
        let mut changes = Vec::new();
        self.made.retain(|name, _| {
            if jobs.contains_key(name) {
                return true;
            }
            if !written.contains_key(name) {
                changes.push((name.clone(), None));
            }
            false
        });
        for (name, job) in jobs {
            let options = job.options;
            let style = options.style.as_deref();
            let mut written_style = false;
            let style_file = style
                .filter(|s| relative(s) && !s.ends_with(".xdy"))
                .and_then(|s| {
                    let path = plain_name(s);
                    if let Some(data) = written
                        .get(path)
                        .or_else(|| written.get(&format!("./{path}")))
                    {
                        written_style = true;
                        return Some(HostFile {
                            path: path.into(),
                            data: data.clone(),
                        });
                    }
                    host.read(s, FileKind::IndexStyle)
                });
            let project_style = style_file
                .as_ref()
                .filter(|f| !written_style && relative(&f.path))
                .map(|f| f.path.to_string());
            let files = Files {
                inputs: job.inputs.iter().map(|name| (*name).to_owned()).collect(),
                output: name.clone(),
                transcript: job.transcript,
            };
            if let Some(last) = self.made.get(&name)
                && last.files == files
                && last.options == options
                && last.project_style == project_style
                && last.written_style == written_style
                && last.result.reads.iter().all(|r| match r.kind {
                    Kind::Index => r.data.as_ref() == written.get(&r.name),
                    Kind::Style => r.data.as_ref() == style_file.as_ref().map(|file| &file.data),
                    Kind::Log => r.data.as_deref() == Some(log),
                })
            {
                continue;
            }
            let mut result = if style.is_some_and(|s| s.ends_with(".xdy")) {
                Output {
                    messages: vec![Message {
                        severity: Severity::Error,
                        text: format!("{} requires xindy, which is unavailable", job.inputs[0]),
                        file: None,
                        line: None,
                    }],
                    worst: Some(Severity::Fatal),
                    ..Output::default()
                }
            } else {
                tex_index::run(
                    &files,
                    &options,
                    tex_index::Limits::default(),
                    &mut |path, kind| {
                        let (path, data) = match kind {
                            Kind::Index => (path.to_owned(), written.get(path)?.clone()),
                            Kind::Style => {
                                let file = style_file.as_ref()?;
                                (file.path.to_string(), file.data.clone())
                            }
                            Kind::Log => (path.to_owned(), Arc::from(log)),
                        };
                        Some(tex_index::File { path, data })
                    },
                )
            };
            // A failed tool must not hide a finished index shipped with a paper.
            let generated = (result.status() == 0).then(|| std::mem::take(&mut result.ind).into());
            changes.push((name.clone(), generated));
            result.ilg = Vec::new();
            self.made.insert(
                name,
                Made {
                    files,
                    options,
                    result,
                    project_style,
                    written_style,
                },
            );
        }
        changes
    }

    pub fn messages(&self) -> impl Iterator<Item = (&Message, bool)> {
        self.made.values().flat_map(|made| {
            made.result.messages.iter().map(|message| {
                let project = message.file.is_some() && message.file == made.project_style;
                (message, project)
            })
        })
    }

    pub fn sources(&self) -> impl Iterator<Item = (&str, FileKind, bool)> {
        self.made
            .values()
            .filter(|made| !made.written_style)
            .flat_map(|made| {
                made.result
                    .reads
                    .iter()
                    .filter(|r| r.kind == Kind::Style && relative(&r.name))
                    .map(|r| (r.name.as_str(), FileKind::IndexStyle, r.data.is_some()))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_class_glossary_and_imakeidx_select_their_styles() {
        let mut written = Written::new();
        for name in ["main.idx", "./main.glo", "people.idx"] {
            written.insert(name.into(), Arc::from([]));
        }
        let log = b"(imakeidx)   `makeindex -cl -s people.ist people.idx'\n";
        let jobs = requested(&["ltxdoc.cls"], &written, log);
        assert_eq!(jobs["main.ind"].options.style.as_deref(), Some("gind.ist"));
        assert_eq!(jobs["main.gls"].options.style.as_deref(), Some("gglo.ist"));
        let people = &jobs["people.ind"].options;
        assert!(people.letters && people.compress);
        assert_eq!(people.style.as_deref(), Some("people.ist"));

        let aux = br"\@newglossary{main}{glg}{out}{glo}
\@istfilename{main.ist}
\@glsorder{letter}
";
        written.insert("main.aux".into(), aux.as_slice().into());
        let jobs = requested(&[], &written, b"");
        assert!(!jobs.contains_key("main.gls"));
        assert!(jobs["main.out"].options.letters);
        assert_eq!(jobs["main.out"].options.style.as_deref(), Some("main.ist"));
    }

    struct NoReads;
    impl Host for NoReads {
        fn read(&mut self, name: &str, _: FileKind) -> Option<HostFile> {
            panic!("unexpected request: {name}");
        }
    }

    #[test]
    fn quoted_package_arguments_select_written_files_and_a_custom_output() {
        let mut written = Written::new();
        written.insert(
            "./first.idx".into(),
            b"\\indexentry{Beta}{1}\n".as_slice().into(),
        );
        written.insert(
            "part two.idx".into(),
            b"\\indexentry{Alpha}{2}\n".as_slice().into(),
        );
        written.insert(
            "book style.ist".into(),
            br#"delim_0 " : ""#.as_slice().into(),
        );
        let log = br#"(imakeidx) `makeindex -s 'book style.ist' -o "./book index.ind" first.idx 'part two.idx''"#;
        let mut indexes = Indexes::default();
        let check = |changes: Vec<Change>, page: u8| {
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].0, "book index.ind");
            let ind = std::str::from_utf8(changes[0].1.as_ref().unwrap()).unwrap();
            assert!(ind.contains(&format!("Alpha : {page}")));
            assert!(ind.contains("Beta : 1"));
        };
        check(indexes.update(&[], &written, log, &mut NoReads), 2);
        assert!(indexes.update(&[], &written, log, &mut NoReads).is_empty());
        written.insert(
            "part two.idx".into(),
            b"\\indexentry{Alpha}{7}\n".as_slice().into(),
        );
        check(indexes.update(&[], &written, log, &mut NoReads), 7);
        written.remove("part two.idx");
        let changes = indexes.update(&[], &written, log, &mut NoReads);
        assert!(changes.contains(&("book index.ind".into(), None)));
        assert!(
            changes
                .iter()
                .any(|(name, data)| name == "first.ind" && data.is_some())
        );
    }

    #[test]
    fn a_combined_index_depends_on_input_order() {
        let mut written = Written::new();
        written.insert(
            "front.idx".into(),
            b"\\indexentry{x}{iv}\n".as_slice().into(),
        );
        written.insert(
            "body.idx".into(),
            b"\\indexentry{x}{c}\n\\indexentry{x}{1}\n"
                .as_slice()
                .into(),
        );
        let mut indexes = Indexes::default();
        for (inputs, pages) in [
            ("front.idx body.idx", "iv, c, 1"),
            ("body.idx front.idx", "iv, 1, c"),
        ] {
            let log = format!("runsystem(makeindex -o all.ind {inputs})...disabled.");
            let changes = indexes.update(&[], &written, log.as_bytes(), &mut NoReads);
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].0, "all.ind");
            let ind = std::str::from_utf8(changes[0].1.as_ref().unwrap()).unwrap();
            assert!(ind.contains(pages), "{ind}");
        }
    }

    #[test]
    fn unsupported_commands_do_not_replace_automatic_jobs() {
        let mut written = Written::new();
        for name in ["first.idx", "other.idx", "./kept.ind"] {
            written.insert(name.into(), Arc::from([]));
        }
        for args in [
            "-i first.idx",
            "-Z first.idx",
            "first.idx -",
            "first.idx missing.idx",
            "first.idx ./first.idx",
            "-o ../all.ind first.idx",
            "-o /all.ind first.idx",
            "-o chapter/./all.ind first.idx",
            "-o chapter.tex first.idx",
            "-o kept.ind first.idx",
            "-o other.ind first.idx",
            "-t ../all.ilg first.idx",
            "-s 'unclosed first.idx",
            "-s 'style'.ist first.idx",
            "-s \"$name.ist\" first.idx",
            "first.idx | other.idx",
        ] {
            let log = format!("runsystem(makeindex -c {args})...disabled.");
            let jobs = requested(&[], &written, log.as_bytes());
            assert_eq!(jobs.len(), 2, "{args}");
            assert!(!jobs["first.ind"].options.compress, "{args}");
            assert!(!jobs["other.ind"].options.compress, "{args}");
        }
    }

    #[test]
    fn unchanged_entries_do_not_rebuild_or_expose_generated_source_positions() {
        let mut written = Written::new();
        written.insert("paper.idx".into(), b"broken entry\n".as_slice().into());
        let mut indexes = Indexes::default();
        let changes = indexes.update(&[], &written, b"", &mut NoReads);
        assert_eq!(changes, [("paper.ind".into(), Some(Arc::from([])))]);
        assert!(indexes.messages().any(|(_, in_style)| !in_style));
        assert!(indexes.update(&[], &written, b"", &mut NoReads).is_empty());
        written.clear();
        let changes = indexes.update(&[], &written, b"", &mut NoReads);
        assert_eq!(changes, [("paper.ind".into(), None)]);
        assert_eq!(indexes.messages().count(), 0);
    }

    #[test]
    fn xindy_and_paths_outside_the_project_are_diagnosed_without_host_reads() {
        let mut written = Written::new();
        written.insert("main.glo".into(), Arc::from([]));
        written.insert("main.idx".into(), Arc::from([]));
        let aux = br"\@istfilename{main.xdy}";
        written.insert("main.aux".into(), aux.as_slice().into());
        let log = b"runsystem(makeindex -s ../outside.ist main.idx)...disabled.\n";
        let mut indexes = Indexes::default();
        let changes = indexes.update(&[], &written, log, &mut NoReads);
        assert!(changes.iter().all(|(_, data)| data.is_none()));
        assert_eq!(changes.len(), 2);
        assert!(indexes.messages().any(|(m, _)| m.text.contains("xindy")));
        assert_eq!(indexes.sources().count(), 0);
    }
}
