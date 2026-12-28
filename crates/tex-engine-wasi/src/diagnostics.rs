//! Errors and warnings of a run, for a list next to the editor.

use serde::Serialize;
use tex_engine::state::ErrorRecord;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub level: Level,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
}

pub fn from_error(error: &ErrorRecord, entry: &str) -> Diagnostic {
    let mut message = error.message.clone();
    if message == "Undefined control sequence" {
        // The context ends with the name.
        let seen = error.context.lines().next().unwrap_or_default();
        if let Some(at) = seen.rfind('\\') {
            message = format!("{message}: {}", seen[at..].trim_end());
        }
    }
    Diagnostic {
        level: Level::Error,
        file: Some(error.file.as_deref().unwrap_or(entry).to_owned()),
        line: u32::try_from(error.line).ok().filter(|&line| line > 0),
        message,
    }
}

/// Warnings of LaTeX, its classes and packages in a transcript with unbroken lines.
pub fn warnings(log: &str, entry: &str) -> Vec<Diagnostic> {
    let mut found: Vec<Diagnostic> = Vec::new();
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
        let mut message = line.trim_end().to_owned();
        // `(package)     continuation`
        while let Some(next) = lines.next_if(|next| next.starts_with('(') && next.contains(")  ")) {
            let text = next.split_once(')').map_or("", |(_, text)| text.trim());
            message.push(' ');
            message.push_str(text);
        }
        if found.iter().all(|old| old.message != message) {
            found.push(Diagnostic {
                level: Level::Warning,
                file: Some(entry.to_owned()),
                line: input_line(&message),
                message,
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
        };
        assert_eq!(
            from_error(&error, "main.tex"),
            Diagnostic {
                level: Level::Error,
                file: Some("main.tex".into()),
                line: Some(7),
                message: "Undefined control sequence: \\nothing".into(),
            }
        );
        error.file = Some("part.tex".into());
        error.line = 0;
        let place = from_error(&error, "main.tex");
        assert_eq!(
            (place.file.as_deref(), place.line),
            (Some("part.tex"), None)
        );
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
        assert_eq!(found[0].line, Some(12));
        assert_eq!(found[1].line, Some(3));
        assert!(
            found[1]
                .message
                .ends_with("string: removing `\\cite' on input line 3.")
        );
    }
}
