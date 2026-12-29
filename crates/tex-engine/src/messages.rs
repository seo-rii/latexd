//! Errors and warnings of a session, for a list next to an editor.

use tex_bibtex::Severity;

use crate::session::Session;
use crate::state::ErrorRecord;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub level: Level,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub text: String,
}

impl Session {
    /// The messages of the last run, bibliographies and indexes.
    pub fn messages(&self, entry: &str) -> Vec<Message> {
        let engine = self.engine();
        let errors = engine.errors.iter();
        let mut found: Vec<Message> = errors.map(|error| from_error(error, entry)).collect();
        found.extend(self.bibliographies().messages().map(from_bibliography));
        for (message, in_project_style) in self.indexes().messages() {
            found.push(Message {
                level: match message.severity {
                    tex_index::Severity::Warning => Level::Warning,
                    _ => Level::Error,
                },
                file: message.file.clone().filter(|_| in_project_style),
                line: message
                    .line
                    .filter(|_| in_project_style)
                    .and_then(|n| n.try_into().ok()),
                text: format!("MakeIndex: {}", message.text),
            });
        }
        found.extend(warnings(&String::from_utf8_lossy(&engine.log_file), entry));
        found
    }
}

/// LaTeX ends its errors with a hint for a person at a terminal: `See the LaTeX manual
/// ... for explanation. Type H <return> for immediate help`.
fn without_hint(message: &str) -> &str {
    let hint = message.rfind("Type H <return>");
    let end = hint.map(|at| message[..at].rfind(" See the ").unwrap_or(at));
    let message = message[..end.unwrap_or(message.len())].trim_end();
    message.strip_suffix('.').unwrap_or(message)
}

fn from_error(error: &ErrorRecord, entry: &str) -> Message {
    let mut text = without_hint(&error.message).to_owned();
    if text == "Undefined control sequence" {
        // The context ends with the name.
        let seen = error.context.lines().next().unwrap_or_default();
        if let Some(at) = seen.rfind('\\') {
            text = format!("{text}: {}", seen[at..].trim_end());
        }
    }
    Message {
        level: Level::Error,
        file: Some(error.file.as_deref().unwrap_or(entry).to_owned()),
        line: u32::try_from(error.line).ok().filter(|&line| line > 0),
        text,
    }
}

/// Only the places in databases say something to an author. The others are in the style
/// or in an `.aux` file.
fn from_bibliography(message: &tex_bibtex::Message) -> Message {
    let in_database = message.file.as_ref().filter(|file| file.ends_with(".bib"));
    let line = message.line.filter(|_| in_database.is_some());
    Message {
        level: match message.severity {
            Severity::Warning => Level::Warning,
            _ => Level::Error,
        },
        file: in_database.cloned(),
        line: line.and_then(|line| line.try_into().ok()),
        text: format!("BibTeX: {}", message.text),
    }
}

/// Warnings of LaTeX, its classes and packages in a transcript with unbroken lines, each
/// with the input line that it names.
fn warnings(log: &str, entry: &str) -> Vec<Message> {
    let mut found: Vec<Message> = Vec::new();
    let mut lines = log.lines().peekable();
    while let Some(line) = lines.next() {
        let producer = line.split_once(" Warning: ").map(|(producer, _)| producer);
        let known = producer.is_some_and(|producer| {
            matches!(producer, "LaTeX" | "LaTeX Font")
                || producer.starts_with("Package ")
                || producer.starts_with("Class ")
        });
        if !known {
            continue;
        }
        let mut text = line.trim_end().to_owned();
        // `(package)     continuation`
        while let Some(next) = lines.next_if(|next| next.starts_with('(') && next.contains(")  ")) {
            text.push(' ');
            text.push_str(next.split_once(')').map_or("", |(_, rest)| rest.trim()));
        }
        if found.iter().all(|old| old.text != text) {
            found.push(Message {
                level: Level::Warning,
                file: Some(entry.to_owned()),
                line: input_line(&text),
                text,
            });
        }
    }
    found
}

fn input_line(message: &str) -> Option<u32> {
    let (_, rest) = message.split_once("on input line ")?;
    let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_have_a_place_and_the_unknown_name() {
        let mut error = ErrorRecord {
            message: "Undefined control sequence".into(),
            context: "l.7 Some \\nothing\n              words.".into(),
            file: None,
            line: 7,
            place: Default::default(),
        };
        let message = from_error(&error, "main.tex");
        assert_eq!(message.text, "Undefined control sequence: \\nothing");
        assert_eq!(message.level, Level::Error);
        let place = |message: Message| (message.file.unwrap(), message.line);
        assert_eq!(place(message), ("main.tex".into(), Some(7)));
        error.file = Some("part.tex".into());
        error.line = 0;
        let message = from_error(&error, "main.tex");
        assert_eq!(place(message), ("part.tex".into(), None));
    }

    #[test]
    fn hints_for_a_terminal_are_left_out() {
        for (message, shown) in [
            (
                "LaTeX Error: \\begin{a} ended by \\end{b}. See the LaTeX manual or LaTeX \
                 Companion for explanation. Type H <return> for immediate help",
                "LaTeX Error: \\begin{a} ended by \\end{b}",
            ),
            (
                "Package x Error: Wrong. Type H <return> for immediate help",
                "Package x Error: Wrong",
            ),
            ("See the light. Type", "See the light. Type"),
        ] {
            assert_eq!(without_hint(message), shown);
        }
    }

    #[test]
    fn only_places_in_databases_are_shown() {
        let message = |file: &str| tex_bibtex::Message {
            severity: Severity::Warning,
            text: "empty year in a".into(),
            file: Some(file.into()),
            line: Some(3),
        };
        let shown = from_bibliography(&message("refs.bib"));
        assert_eq!(
            (shown.file.as_deref(), shown.line),
            (Some("refs.bib"), Some(3))
        );
        assert_eq!(shown.text, "BibTeX: empty year in a");
        let shown = from_bibliography(&message("plain.bst"));
        assert_eq!((shown.file, shown.line), (None, None));
    }

    #[test]
    fn warnings_are_joined_and_listed_once() {
        let log = "\
LaTeX Warning: Citation `a' on page 1 undefined on input line 12.

Package hyperref Warning: Token not allowed in a PDF string:
(hyperref)                removing `\\cite' on input line 3.

LaTeX Warning: Citation `a' on page 1 undefined on input line 12.
Some Warning: text of the document
";
        let found = warnings(log, "main.tex");
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].line, found[1].line), (Some(12), Some(3)));
        assert!(
            found[1]
                .text
                .ends_with("string: removing `\\cite' on input line 3.")
        );
    }
}
