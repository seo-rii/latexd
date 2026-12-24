//! Structured messages from an engine transcript.

use camino::{Utf8Path, Utf8PathBuf};

use crate::platform;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Message {
    pub severity: Severity,
    pub file: Option<Utf8PathBuf>,
    pub line: Option<u32>,
    pub text: String,
}

const MAX_MESSAGES: usize = 200;
/// How much TeX shows of what it was reading.
const CONTEXT_LINES: usize = 40;

/// Parses a transcript written with `-file-line-error` and long lines.
/// `directory` is the engine's working directory relative to the project.
pub fn parse_transcript(transcript: &str, directory: &Utf8Path) -> Vec<Message> {
    let mut messages: Vec<Message> = Vec::new();
    let mut lines = transcript.lines().peekable();
    while let Some(line) = lines.next() {
        if messages.len() >= MAX_MESSAGES {
            break;
        }
        let message = if line.starts_with('\t') {
            // Lua lists the functions that led to an error like this.
            continue;
        } else if let Some((_, _, "")) = split_file_line(line) {
            // An error of a package in Lua: the place of `error`, and then the message.
            let Some(text) = lines.next_if(|next| !next.is_empty()) else {
                continue;
            };
            Message {
                severity: Severity::Error,
                file: None,
                line: input_line(text),
                text: text.to_owned(),
            }
        } else if let Some((_, text)) = line.split_once("[\\directlua]:") {
            // The number counts the lines of the code. Where that is comes after the error.
            Message {
                severity: Severity::Error,
                file: None,
                line: lines.clone().take(CONTEXT_LINES).find_map(|next| {
                    let (number, _) = next.strip_prefix("l.")?.split_once(' ')?;
                    number.parse().ok()
                }),
                text: text
                    .split_once(": ")
                    .map_or(text, |(_, text)| text)
                    .to_owned(),
            }
        } else if let Some((file, number, text)) = split_file_line(line) {
            // Lua shortens a long name, which can follow something else.
            let file = file.rfind("...").map_or(file, |start| &file[start..]);
            Message {
                severity: Severity::Error,
                file: Some(platform::slashes(
                    directory.join(file.strip_prefix("./").unwrap_or(file)),
                )),
                line: Some(number),
                text: text.to_owned(),
            }
        } else if let Some(text) = line.strip_prefix("! ").or_else(|| {
            // Errors for which there is no PDF, such as a font that cannot be found.
            line.strip_prefix('!')
                .filter(|text| text.starts_with("pdfTeX error: "))
        }) {
            Message {
                severity: Severity::Error,
                file: None,
                line: None,
                text: text.to_owned(),
            }
        } else if is_warning(line) {
            let mut text = line.to_owned();
            while let Some(next) = lines.peek() {
                // Continuations repeat the package name: `(hyperref)   more`.
                let Some(rest) = next
                    .strip_prefix('(')
                    .and_then(|rest| rest.split_once(')'))
                    .filter(|(name, rest)| line.contains(*name) && rest.starts_with("  "))
                    .map(|(_, rest)| rest.trim())
                else {
                    break;
                };
                text.push(' ');
                text.push_str(rest);
                lines.next();
            }
            Message {
                severity: Severity::Warning,
                file: None,
                line: input_line(&text),
                text,
            }
        } else {
            continue;
        };
        if !messages.contains(&message) {
            messages.push(message);
        }
    }
    messages
}

fn is_warning(line: &str) -> bool {
    line.starts_with("LaTeX Warning: ")
        || (["Package ", "Class ", "Module "]
            .iter()
            .any(|kind| line.starts_with(kind))
            && line.contains(" Warning: "))
}

fn input_line(text: &str) -> Option<u32> {
    let (_, rest) = text.rsplit_once("on input line ")?;
    rest.trim_end_matches('.').parse().ok()
}

fn split_file_line(line: &str) -> Option<(&str, u32, &str)> {
    for (index, _) in line.match_indices(':') {
        let rest = &line[index + 1..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with(": ") {
            let file = &line[..index];
            // Prose can contain `word:12: ` too; engines report real file names.
            if file.is_empty() || !file.contains('.') || file.contains(['{', '\\', '<']) {
                return None;
            }
            return Some((file, rest[..digits].parse().ok()?, &rest[digits + 2..]));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_and_wrapped_warnings_keep_their_location() {
        let messages = parse_transcript(
            "(./main.tex\n./sections/intro.tex:12: Undefined control sequence.\nl.12 \\foo\n\
             Package hyperref Warning: Token not allowed in a PDF string:\n\
             (hyperref)                removing `math shift' on input line 7.\n\
             LaTeX Warning: Reference `a' on page 1 undefined on input line 9.\n\
             LaTeX Font Warning: ignored\nTime: 12:30: noise\n! Emergency stop.\n\
             !pdfTeX error: pdflatex (file bbm10): Font bbm10 at 600 not found\n",
            Utf8Path::new("paper"),
        );
        assert_eq!(
            messages
                .iter()
                .map(|message| (
                    message.severity,
                    message.file.as_ref().map(|file| file.as_str()),
                    message.line
                ))
                .collect::<Vec<_>>(),
            [
                (Severity::Error, Some("paper/sections/intro.tex"), Some(12)),
                (Severity::Warning, None, Some(7)),
                (Severity::Warning, None, Some(9)),
                (Severity::Error, None, None),
                (Severity::Error, None, None),
            ]
        );
        assert!(
            messages[1]
                .text
                .ends_with("removing `math shift' on input line 7.")
        );
    }

    #[test]
    fn errors_of_lua_say_what_is_wrong() {
        let messages = parse_transcript(
            "/texmf/ltluatex.lua:109: \nModule luamplib Error: see above messages on input line 7\n\n\
             stack traceback:\n\t[C]: in function 'error'\n\
             \t/texmf/ltluatex.lua:109: in function </texmf/ltluatex.lua:108>\n\
             Module luamplib Warning: no figures\n(luamplib)               here on input line 9\n\
             ./main.tex:12: attempt to index a nil value.\n\
             {pdftex.map}][\\directlua]:1: attempt to call a nil value\nstack traceback:\n\
             \t[\\directlua]:1: in main chunk.\nl.46 \\words\n         {}\n\
             (./table.tmp...share/odsfile.lua:18: attempt to add\n",
            Utf8Path::new(""),
        );
        assert_eq!(
            messages
                .iter()
                .map(|message| (message.line, message.text.as_str()))
                .collect::<Vec<_>>(),
            [
                (
                    Some(7),
                    "Module luamplib Error: see above messages on input line 7"
                ),
                (
                    Some(9),
                    "Module luamplib Warning: no figures here on input line 9"
                ),
                (Some(12), "attempt to index a nil value."),
                (Some(46), "attempt to call a nil value"),
                (Some(18), "attempt to add"),
            ]
        );
        assert_eq!(
            messages[4].file.as_deref(),
            Some(Utf8Path::new("...share/odsfile.lua"))
        );
    }
}
