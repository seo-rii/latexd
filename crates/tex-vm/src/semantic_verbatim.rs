use std::collections::VecDeque;

use tex_lexer::Mouth;
use tex_tokens::{CatCode, Token, TokenKind};

use crate::{
    Vm, VmDiagnostic, VmDiagnosticKind, command::InlineVerbatimCommand, input::QueueItem,
    read_bracket_source_argument,
};

/// Literal text of `\verb|..|` or `\lstinline{..}` as byte offsets in a source.
pub(super) struct InlineVerbatimSource {
    pub(super) content_start: usize,
    pub(super) content_end: usize,
    pub(super) after: usize,
}

/// Finds the literal text after a `\verb` or `\lstinline` that ends at `index`.
///
/// Text without its closing delimiter ends with the line, as in the LaTeX kernel.
pub(super) fn read_inline_verbatim_source(
    source: &str,
    command: &str,
    index: usize,
) -> Option<InlineVerbatimSource> {
    let bytes = source.as_bytes();
    let skip_spaces = |mut index: usize| {
        while matches!(bytes.get(index), Some(b' ' | b'\t')) {
            index += 1;
        }
        index
    };
    let mut cursor = skip_spaces(index);
    match command {
        "verb" => {
            if bytes.get(cursor) == Some(&b'*') {
                cursor += 1;
            }
        }
        "lstinline" => {
            if let Some((_, _, _, after)) = read_bracket_source_argument(source, cursor) {
                cursor = skip_spaces(after);
            }
        }
        _ => return None,
    }
    let delimiter = source.get(cursor..)?.chars().next()?;
    if matches!(delimiter, '\n' | '\r') {
        return None;
    }
    let braced = command == "lstinline" && delimiter == '{';
    let content_start = cursor + delimiter.len_utf8();
    let mut depth = 0usize;
    for (offset, ch) in source[content_start..].char_indices() {
        let content_end = content_start + offset;
        match ch {
            '\n' | '\r' => {
                return Some(InlineVerbatimSource {
                    content_start,
                    content_end,
                    after: content_end,
                });
            }
            '{' if braced => depth += 1,
            '}' if braced && depth > 0 => depth -= 1,
            ch if ch == delimiter || (braced && ch == '}') => {
                return Some(InlineVerbatimSource {
                    content_start,
                    content_end,
                    after: content_end + ch.len_utf8(),
                });
            }
            _ => {}
        }
    }
    Some(InlineVerbatimSource {
        content_start,
        content_end: source.len(),
        after: source.len(),
    })
}

/// Private-use copies of ASCII characters. The text normalizers and the table
/// scanner give several ASCII characters a meaning and leave these alone.
const PROTECTED_ASCII: u32 = 0xF0000;

pub(super) fn protect_verbatim_character(ch: char) -> char {
    if ch.is_ascii() && !ch.is_ascii_alphanumeric() {
        char::from_u32(PROTECTED_ASCII + ch as u32).expect("private-use character")
    } else {
        ch
    }
}

/// Undoes the protection that [`ProtectedVerbatim`] adds.
pub(super) fn restore_verbatim_text(text: String) -> String {
    let restore = |ch: char| {
        (ch as u32)
            .checked_sub(PROTECTED_ASCII)
            .and_then(|code| u8::try_from(code).ok())
            .filter(u8::is_ascii)
            .map(char::from)
    };
    if text.chars().any(|ch| restore(ch).is_some()) {
        text.chars().map(|ch| restore(ch).unwrap_or(ch)).collect()
    } else {
        text
    }
}

/// Source text in which protected literal text replaces `\verb` and `\lstinline`.
pub(super) struct ProtectedVerbatim {
    pub(super) text: String,
    /// Offsets after each replacement, in `text` and in the source.
    resume_offsets: Vec<(usize, usize)>,
}

impl ProtectedVerbatim {
    /// Returns `None` when there is nothing to protect.
    pub(super) fn new(source: &str) -> Option<Self> {
        if !source.contains("\\verb") && !source.contains("\\lstinline") {
            return None;
        }
        let bytes = source.as_bytes();
        let mut protected = Self {
            text: String::new(),
            resume_offsets: Vec::new(),
        };
        let mut copied = 0;
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] != b'\\' {
                index += 1;
                continue;
            }
            let name_start = index + 1;
            let mut name_end = name_start;
            while bytes.get(name_end).is_some_and(u8::is_ascii_alphabetic) {
                name_end += 1;
            }
            if name_end == name_start {
                // The second character can be a backslash that starts nothing.
                index += 2;
                continue;
            }
            if let Some(verbatim) =
                read_inline_verbatim_source(source, &source[name_start..name_end], name_end)
            {
                protected.text.push_str(&source[copied..index]);
                protected.text.extend(
                    source[verbatim.content_start..verbatim.content_end]
                        .chars()
                        .map(protect_verbatim_character),
                );
                copied = verbatim.after;
                protected
                    .resume_offsets
                    .push((protected.text.len(), copied));
                index = copied;
            } else {
                index = name_end;
            }
        }
        if protected.resume_offsets.is_empty() {
            return None;
        }
        protected.text.push_str(&source[copied..]);
        Some(protected)
    }

    /// Maps an offset outside the replacements back to the source.
    pub(super) fn source_offset(&self, offset: usize) -> usize {
        let after = self
            .resume_offsets
            .partition_point(|(resume, _)| *resume <= offset);
        match after.checked_sub(1).map(|index| self.resume_offsets[index]) {
            Some((resume, source)) => source + (offset - resume),
            None => offset,
        }
    }
}

#[derive(Debug, Default)]
struct InlineVerbatim {
    /// Characters with their source offsets.
    content: Vec<(char, u32, u32)>,
    /// Source range of everything that was read after the command.
    argument: Option<(u32, u32)>,
    terminated: bool,
}

impl InlineVerbatim {
    fn consume(&mut self, start: usize, end: usize) {
        let (start, end) = (start as u32, end as u32);
        self.argument = Some(match self.argument {
            Some((first, last)) => (first.min(start), last.max(end)),
            None => (start, end),
        });
    }

    fn read_prefix_from_source(
        &mut self,
        command: InlineVerbatimCommand,
        queue: &mut VecDeque<QueueItem>,
    ) {
        let Some(QueueItem::CharacterSource(mouth)) = queue.front_mut() else {
            return;
        };
        skip_raw_spaces(mouth);
        match (command, mouth.peek_raw_char()) {
            (InlineVerbatimCommand::Verb, Some(('*', start, end))) => {
                mouth.next_raw_char();
                self.consume(start, end);
            }
            (InlineVerbatimCommand::ListingsInline, Some(('[', _, _))) => {
                let mut depth = 0usize;
                while let Some((ch, start, end)) = mouth.next_raw_char() {
                    self.consume(start, end);
                    match ch {
                        '{' => depth += 1,
                        '}' => depth = depth.saturating_sub(1),
                        ']' if depth == 0 => break,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn read_body_from_source(
        &mut self,
        command: InlineVerbatimCommand,
        queue: &mut VecDeque<QueueItem>,
    ) {
        let Some(QueueItem::CharacterSource(mouth)) = queue.front_mut() else {
            return;
        };
        skip_raw_spaces(mouth);
        let Some((delimiter, start, end)) = peek_raw_char_in_line(mouth) else {
            return;
        };
        mouth.next_raw_char();
        self.consume(start, end);
        let braced = matches!(command, InlineVerbatimCommand::ListingsInline) && delimiter == '{';
        let mut depth = 0usize;
        while let Some((ch, start, end)) = peek_raw_char_in_line(mouth) {
            mouth.next_raw_char();
            self.consume(start, end);
            match ch {
                '{' if braced => depth += 1,
                '}' if braced && depth > 0 => depth -= 1,
                ch if ch == delimiter || (braced && ch == '}') => {
                    self.terminated = true;
                    break;
                }
                _ => {}
            }
            let ch = if ch == '\t' { ' ' } else { ch };
            self.content.push((ch, start as u32, end as u32));
        }
    }
}

fn skip_raw_spaces(mouth: &mut Mouth) {
    while matches!(mouth.peek_raw_char(), Some((' ' | '\t', _, _))) {
        mouth.next_raw_char();
    }
}

fn peek_raw_char_in_line(mouth: &Mouth) -> Option<(char, usize, usize)> {
    mouth.peek_raw_char().filter(|(ch, _, _)| *ch != '\n')
}

impl Vm<'_> {
    pub(super) fn execute_inline_verbatim(
        &mut self,
        command: InlineVerbatimCommand,
        start_utf8: u32,
        end_utf8: u32,
        queue: &mut VecDeque<QueueItem>,
    ) {
        let mut verbatim = InlineVerbatim::default();
        self.skip_before_inline_verbatim_input(queue);
        match queue.front() {
            Some(QueueItem::CharacterSource(_)) => {
                verbatim.read_prefix_from_source(command, queue);
            }
            Some(QueueItem::Token(_)) => {
                self.read_inline_verbatim_prefix_from_tokens(command, &mut verbatim, queue);
            }
            Some(QueueItem::ModuleEnd { .. }) | None => {}
        }
        self.skip_before_inline_verbatim_input(queue);
        match queue.front() {
            Some(QueueItem::CharacterSource(_)) => verbatim.read_body_from_source(command, queue),
            Some(QueueItem::Token(_)) => {
                self.read_inline_verbatim_body_from_tokens(command, &mut verbatim, queue);
            }
            Some(QueueItem::ModuleEnd { .. }) | None => {}
        }
        if !verbatim.terminated {
            self.diagnostics.push(VmDiagnostic {
                kind: VmDiagnosticKind::ExplicitError,
                detail: format!(
                    "\\{} ended by end of line",
                    match command {
                        InlineVerbatimCommand::Verb => "verb",
                        InlineVerbatimCommand::ListingsInline => "lstinline",
                    }
                ),
            });
        }

        self.flush_executed_text_capture();
        for (start_utf8, end_utf8) in [Some((start_utf8, end_utf8)), verbatim.argument]
            .into_iter()
            .flatten()
        {
            self.record_executed_inline_text_range(start_utf8, end_utf8);
            self.last_token_end_utf8 = end_utf8;
        }
        let output_start = self.output.len();
        for (ch, start_utf8, end_utf8) in verbatim.content {
            self.capture_executed_math_character(ch);
            self.capture_executed_text_character(ch, start_utf8, end_utf8);
            self.push_legacy_output_char(ch);
        }
        self.verbatim_output_ranges
            .push(output_start..self.output.len());
        self.flush_executed_text_capture();
    }

    /// Returns the output of a capture that started at `start`, with inline
    /// verbatim text protected until [`restore_verbatim_text`] runs.
    pub(super) fn captured_output_since(&self, start: usize) -> String {
        self.captured_output_between(start..self.output.len())
    }

    /// The same for a part of the output that no verbatim text crosses.
    pub(super) fn captured_output_between(&self, part: std::ops::Range<usize>) -> String {
        let std::ops::Range { start, end } = part;
        let mut captured = String::new();
        let mut copied = start;
        let first = self
            .verbatim_output_ranges
            .partition_point(|range| range.start < start);
        for range in &self.verbatim_output_ranges[first..] {
            if range.end > end {
                break;
            }
            let (Some(before), Some(literal)) = (
                self.output.get(copied..range.start),
                self.output.get(range.clone()),
            ) else {
                break;
            };
            captured.push_str(before);
            captured.extend(literal.chars().map(protect_verbatim_character));
            copied = range.end;
        }
        captured.push_str(self.output.get(copied..end).unwrap_or_default());
        captured
    }

    /// Skips queued spaces and the end marker of a wrapper macro such as
    /// `\newcommand{\code}{\verb}`, which stands between the command and its
    /// delimiter. This must not turn the source that follows into tokens.
    fn skip_before_inline_verbatim_input(&mut self, queue: &mut VecDeque<QueueItem>) {
        while let Some(QueueItem::Token(token)) = queue.front() {
            let token = token.clone();
            let is_space = matches!(
                token.kind,
                TokenKind::Character {
                    catcode: CatCode::Space,
                    ..
                }
            );
            if !is_space && !self.defer_semantic_expansion_end(&token) {
                break;
            }
            queue.pop_front();
        }
    }

    fn read_inline_verbatim_prefix_from_tokens(
        &mut self,
        command: InlineVerbatimCommand,
        verbatim: &mut InlineVerbatim,
        queue: &mut VecDeque<QueueItem>,
    ) {
        let prefix = match command {
            InlineVerbatimCommand::Verb => '*',
            InlineVerbatimCommand::ListingsInline => '[',
        };
        let Some(QueueItem::Token(token)) = queue.front() else {
            return;
        };
        if !matches!(token.kind, TokenKind::Character { ch, .. } if ch == prefix) {
            return;
        }
        verbatim.consume(token.span.start as usize, token.span.end as usize);
        if prefix == '*' {
            queue.pop_front();
        } else {
            let _ = self.read_optional_bracket_tokens(queue);
            let end = self.last_token_end_utf8 as usize;
            verbatim.consume(end.saturating_sub(1), end);
        }
    }

    /// Restores the text of tokens that were read before the command ran, as in
    /// a macro argument. The source text is used where the tokens come from it.
    fn read_inline_verbatim_body_from_tokens(
        &mut self,
        command: InlineVerbatimCommand,
        verbatim: &mut InlineVerbatim,
        queue: &mut VecDeque<QueueItem>,
    ) {
        let delimiter = match queue.front() {
            Some(QueueItem::Token(Token {
                kind: TokenKind::Character { ch, catcode },
                span,
            })) if *catcode != CatCode::EndGroup => (*ch, *span),
            _ => return,
        };
        let (delimiter, open_span) = delimiter;
        let braced = matches!(command, InlineVerbatimCommand::ListingsInline) && delimiter == '{';
        verbatim.consume(open_span.start as usize, open_span.end as usize);
        queue.pop_front();

        let mut tokens = Vec::new();
        let mut close = None;
        let mut depth = 0usize;
        while let Some(QueueItem::Token(token)) = queue.front() {
            let mut closes = false;
            match token.kind {
                TokenKind::Character { ch, catcode } => {
                    if ch == delimiter && !braced {
                        closes = true;
                    } else if catcode == CatCode::BeginGroup {
                        depth += 1;
                    } else if catcode == CatCode::EndGroup {
                        if depth == 0 && !braced {
                            break;
                        }
                        closes = depth == 0;
                        depth = depth.saturating_sub(1);
                    }
                }
                TokenKind::ControlSequence { name } => {
                    let name = self.interner.resolve(name).unwrap_or("");
                    if name == "par" || name.starts_with("latexd@semantic@") {
                        break;
                    }
                }
            }
            let token = token.clone();
            verbatim.consume(token.span.start as usize, token.span.end as usize);
            queue.pop_front();
            if closes {
                close = Some(token.span.start);
                break;
            }
            tokens.push(token);
        }
        verbatim.terminated = close.is_some();

        let mut characters = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            let (start, end) = (token.span.start, token.span.end);
            match token.kind {
                TokenKind::Character { ch, .. } => characters.push((ch, start, end)),
                TokenKind::ControlSequence { name } => {
                    let name = self.interner.resolve(name).unwrap_or("");
                    characters.push(('\\', start, end));
                    characters.extend(name.chars().map(|ch| (ch, start, end)));
                    // The lexer drops the space that ended a control word.
                    if name.ends_with(|ch: char| ch.is_alphabetic())
                        && matches!(
                            tokens.get(index + 1),
                            Some(Token {
                                kind: TokenKind::Character {
                                    catcode: CatCode::Letter,
                                    ..
                                },
                                ..
                            })
                        )
                    {
                        characters.push((' ', start, end));
                    }
                }
            }
        }
        let content_start = open_span.end;
        let content_end = close
            .or(tokens.last().map(|token| token.span.end))
            .unwrap_or(content_start);
        let without_spaces = |text: &str| {
            text.chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
        };
        let restored = characters.iter().map(|(ch, _, _)| ch).collect::<String>();
        verbatim.content = self
            .render_event_sources
            .get(&self.current_execution_source_path())
            .and_then(|source| source.get(content_start as usize..content_end as usize))
            .filter(|text| without_spaces(text) == without_spaces(&restored))
            .map(|text| {
                text.char_indices()
                    .map(|(offset, ch)| {
                        let start = content_start + offset as u32;
                        let end = start + ch.len_utf8() as u32;
                        (if ch.is_whitespace() { ' ' } else { ch }, start, end)
                    })
                    .collect()
            })
            .unwrap_or(characters);
    }
}
