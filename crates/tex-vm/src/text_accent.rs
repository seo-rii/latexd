use std::collections::{HashSet, VecDeque};

use tex_tokens::{CatCode, Token, TokenKind};
use unicode_normalization::char::{compose, is_combining_mark};

use crate::{
    Vm, builtin_primitive, builtin_text_symbol,
    command::{Meaning, Primitive, TextAccentCommand},
    input::QueueItem,
    read_braced_source_argument, scan_latex_command,
    semantic_math::is_display_math_environment,
    semantic_verbatim::protect_verbatim_character,
};

/// Nested accents, as in Vietnamese names, need two levels.
const MAX_ACCENT_DEPTH: usize = 4;

impl TextAccentCommand {
    const NAMES: [&str; 17] = [
        "'", "`", "\"", "^", "~", "=", ".", "u", "v", "H", "r", "c", "k", "d", "b", "t", "a",
    ];

    pub(super) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "'" => Self::Acute,
            "`" => Self::Grave,
            "\"" => Self::Diaeresis,
            "^" => Self::Circumflex,
            "~" => Self::Tilde,
            "=" => Self::Macron,
            "." => Self::DotAbove,
            "u" => Self::Breve,
            "v" => Self::Caron,
            "H" => Self::DoubleAcute,
            "r" => Self::Ring,
            "c" => Self::Cedilla,
            "k" => Self::Ogonek,
            "d" => Self::DotBelow,
            "b" => Self::MacronBelow,
            "t" => Self::Tie,
            "a" => Self::Tabbing,
            _ => return None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Acute => "'",
            Self::Grave => "`",
            Self::Diaeresis => "\"",
            Self::Circumflex => "^",
            Self::Tilde => "~",
            Self::Macron => "=",
            Self::DotAbove => ".",
            Self::Breve => "u",
            Self::Caron => "v",
            Self::DoubleAcute => "H",
            Self::Ring => "r",
            Self::Cedilla => "c",
            Self::Ogonek => "k",
            Self::DotBelow => "d",
            Self::MacronBelow => "b",
            Self::Tie => "t",
            Self::Tabbing => "a",
        }
    }

    /// The accent that `\a` selects with the character after it. In a tabbing
    /// environment, `\'`, `` \` `` and `\=` have other meanings.
    fn from_tabbing_selector(selector: char) -> Option<Self> {
        match selector {
            '\'' => Some(Self::Acute),
            '`' => Some(Self::Grave),
            '=' => Some(Self::Macron),
            _ => None,
        }
    }

    fn combining_mark(self) -> Option<char> {
        Some(match self {
            Self::Acute => '\u{0301}',
            Self::Grave => '\u{0300}',
            Self::Diaeresis => '\u{0308}',
            Self::Circumflex => '\u{0302}',
            Self::Tilde => '\u{0303}',
            Self::Macron => '\u{0304}',
            Self::DotAbove => '\u{0307}',
            Self::Breve => '\u{0306}',
            Self::Caron => '\u{030c}',
            Self::DoubleAcute => '\u{030b}',
            Self::Ring => '\u{030a}',
            Self::Cedilla => '\u{0327}',
            Self::Ogonek => '\u{0328}',
            Self::DotBelow => '\u{0323}',
            Self::MacronBelow => '\u{0331}',
            Self::Tie => '\u{0361}',
            Self::Tabbing => return None,
        })
    }

    /// The accent alone, as in the `\~{}` of an address.
    fn spacing_text(self) -> &'static str {
        match self {
            Self::Acute => "\u{00b4}",
            Self::Grave => "`",
            Self::Diaeresis => "\u{00a8}",
            Self::Circumflex => "^",
            Self::Tilde => "~",
            Self::Macron => "\u{00af}",
            Self::Cedilla => "\u{00b8}",
            _ => "",
        }
    }

    /// Puts the accent on the first character of `base`.
    ///
    /// The result is precomposed only within Latin-1 and Latin Extended-A.
    /// Other combinations keep the base letter and a combining mark, because
    /// fonts and PDF encodings often have no glyph for the precomposed form.
    fn compose(self, base: &str) -> String {
        const LAST_LATIN_EXTENDED_A: char = '\u{017f}';
        let mut characters = base.chars();
        let Some(first) = characters.next() else {
            return self.spacing_text().to_string();
        };
        let (Some(mark), true) = (self.combining_mark(), first.is_alphanumeric()) else {
            return base.to_string();
        };
        let is_above = !matches!(
            self,
            Self::Cedilla | Self::Ogonek | Self::DotBelow | Self::MacronBelow
        );
        let first = match first {
            '\u{0131}' if is_above => 'i',
            '\u{0237}' if is_above => 'j',
            first => first,
        };
        let rest = characters.as_str();
        if self == Self::DotAbove && matches!(first, 'i' | 'j') {
            return format!("{first}{rest}");
        }
        let marks_end = rest.find(|ch| !is_combining_mark(ch)).unwrap_or(rest.len());
        let (marks, rest) = rest.split_at(marks_end);
        match compose(first, mark) {
            Some(precomposed) if marks.is_empty() && precomposed <= LAST_LATIN_EXTENDED_A => {
                format!("{precomposed}{rest}")
            }
            _ => format!("{first}{marks}{mark}{rest}"),
        }
    }
}

/// Reads the accent command at `index`, such as `\'e`, `\"{\i}` or `\c{c}`.
/// Returns the accented text and the offset after the argument.
///
/// Arguments that need macro expansion give `None`.
pub(super) fn read_source_text_accent(source: &str, index: usize) -> Option<(String, usize)> {
    read_nested_source_text_accent(source, index, MAX_ACCENT_DEPTH)
}

fn read_nested_source_text_accent(
    source: &str,
    index: usize,
    depth: usize,
) -> Option<(String, usize)> {
    let mut cursor = index + 1;
    let mut accent = TextAccentCommand::from_name(scan_latex_command(source, &mut cursor))?;
    if accent == TextAccentCommand::Tabbing {
        let selector = source.get(cursor..)?.chars().next()?;
        accent = TextAccentCommand::from_tabbing_selector(selector)?;
        cursor += selector.len_utf8();
    }
    let depth = depth.checked_sub(1)?;
    cursor = skip_space_after_command(source, cursor);
    if source[cursor..].starts_with('{') {
        let (argument, _, _, after) = read_braced_source_argument(source, cursor)?;
        let argument = argument.trim();
        if argument.is_empty() {
            return Some((accent.compose(""), after));
        }
        let (base, base_end) = read_source_accent_base(argument, 0, depth)?;
        let rest = &argument[base_end..];
        if rest.contains(['\\', '{', '}', '$', '%', '~']) {
            return None;
        }
        return Some((accent.compose(&base) + rest, after));
    }
    let (base, after) = read_source_accent_base(source, cursor, depth)?;
    Some((accent.compose(&base), after))
}

fn read_source_accent_base(source: &str, index: usize, depth: usize) -> Option<(String, usize)> {
    let first = source.get(index..)?.chars().next()?;
    if first != '\\' {
        return first
            .is_alphanumeric()
            .then(|| (first.to_string(), index + first.len_utf8()));
    }
    let mut after = index + 1;
    let command = scan_latex_command(source, &mut after);
    if let Some(symbol) = builtin_text_symbol(command) {
        return Some((
            symbol.visible_text.to_string(),
            skip_space_after_command(source, after),
        ));
    }
    read_nested_source_text_accent(source, index, depth)
}

/// TeX ignores spaces and one line end after a control word, and before an
/// undelimited argument.
fn skip_space_after_command(source: &str, index: usize) -> usize {
    let rest = &source[index..];
    let space_end = rest
        .find(|ch: char| !ch.is_ascii_whitespace())
        .unwrap_or(rest.len());
    if rest[..space_end].matches('\n').count() > 1 {
        return index;
    }
    index + space_end
}

/// Reads a letter command such as `\o` or `\ss`.
fn read_source_text_letter(source: &str, index: usize) -> Option<(String, usize)> {
    let mut after = index + 1;
    let symbol = builtin_text_symbol(scan_latex_command(source, &mut after))?;
    symbol
        .visible_text
        .chars()
        .all(char::is_alphabetic)
        .then(|| {
            (
                symbol.visible_text.to_string(),
                skip_space_after_command(source, after),
            )
        })
}

/// Replaces the accents and letter commands outside math with their text.
/// Characters with another meaning in TeX source stay protected until
/// [`crate::semantic_verbatim::restore_verbatim_text`] runs. Returns `None`
/// when there is nothing to replace.
pub(super) fn compose_source_text_letters(source: &str) -> Option<String> {
    let mut composed = String::new();
    let mut copied = 0;
    let mut in_math = false;
    let mut index = 0;
    while let Some(offset) = source[index..].find(['\\', '$']) {
        index += offset;
        if source.as_bytes()[index] == b'$' {
            in_math = !in_math;
            index += 1;
            continue;
        }
        if !in_math
            && let Some((text, after)) = read_source_text_accent(source, index)
                .or_else(|| read_source_text_letter(source, index))
        {
            // A table row has ` | ` between cells and ` ; ` after them. The space
            // before these marks is not the one that ends a command.
            let after = if source[..after].ends_with(' ')
                && (source[after..].starts_with("| ") || source[after..].starts_with("; "))
            {
                after - 1
            } else {
                after
            };
            composed.push_str(&source[copied..index]);
            composed.extend(text.chars().map(protect_verbatim_character));
            copied = after;
            index = after;
            continue;
        }
        index += 1;
        match scan_latex_command(source, &mut index) {
            "(" | "[" => in_math = true,
            ")" | "]" => in_math = false,
            command @ ("begin" | "end") => {
                if let Some((environment, _, _, after)) =
                    read_braced_source_argument(source, skip_space_after_command(source, index))
                    && is_display_math_environment(environment.trim())
                {
                    in_math = command == "begin";
                    index = after;
                }
            }
            "ensuremath" if !in_math => {
                if let Some((_, _, _, after)) =
                    read_braced_source_argument(source, skip_space_after_command(source, index))
                {
                    index = after;
                }
            }
            _ => {}
        }
    }
    if copied == 0 {
        return None;
    }
    composed.push_str(&source[copied..]);
    Some(composed)
}

/// The accent command that the definition `\{command}` at `index` replaces.
/// Many documents use names such as `\d` for something else.
pub(super) fn redefined_source_text_accent<'a>(
    source: &'a str,
    command: &str,
    index: usize,
) -> Option<&'a str> {
    if !matches!(
        command,
        "def" | "gdef" | "edef" | "xdef" | "let" | "renewcommand" | "DeclareRobustCommand"
    ) {
        return None;
    }
    let target = source[index..]
        .trim_start_matches(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '*' | '{'))
        .strip_prefix('\\')?;
    let name = scan_latex_command(target, &mut 0);
    TextAccentCommand::from_name(name).map(|_| name)
}

/// Replaces commands that only look like accents with spaces of the same
/// length: the tab commands of tabbing environments and the accent names in
/// `redefined`.
pub(super) fn blank_false_accents(
    source: &str,
    environment: &str,
    redefined: &HashSet<String>,
) -> Option<String> {
    const BEGIN: &str = r"\begin{tabbing}";
    const END: &str = r"\end{tabbing}";
    let mut in_tabbing = environment == "tabbing";
    if !in_tabbing && redefined.is_empty() && !source.contains(BEGIN) {
        return None;
    }
    let mut blanked = String::with_capacity(source.len());
    let mut index = 0;
    while let Some(offset) = source[index..].find('\\') {
        let start = index + offset;
        blanked.push_str(&source[index..start]);
        if source[start..].starts_with(BEGIN) {
            in_tabbing = true;
        } else if source[start..].starts_with(END) {
            in_tabbing = false;
        }
        index = start + 1;
        let command = scan_latex_command(source, &mut index);
        if redefined.contains(command)
            || in_tabbing && matches!(command, "=" | ">" | "<" | "+" | "-" | "'" | "`")
        {
            blanked.push_str("  ");
        } else {
            blanked.push_str(&source[start..index]);
        }
    }
    blanked.push_str(&source[index..]);
    Some(blanked)
}

impl Vm<'_> {
    /// The accent names that the definitions executed so far give another
    /// meaning. The body of a document is scanned without its preamble.
    pub(super) fn redefined_text_accents(&self) -> HashSet<String> {
        TextAccentCommand::NAMES
            .into_iter()
            .filter(|name| {
                self.lookup_meaning(name).is_some_and(|meaning| {
                    !matches!(
                        meaning,
                        Meaning::Primitive(Primitive::TextAccent(accent)) if accent.name() == *name
                    )
                })
            })
            .map(str::to_string)
            .collect()
    }

    pub(super) fn execute_text_accent(
        &mut self,
        accent: TextAccentCommand,
        start_utf8: u32,
        queue: &mut VecDeque<QueueItem>,
    ) {
        if self.legacy_math_output_active || self.executed_math_capture.is_some() {
            // The formula keeps the command and its argument as source.
            return;
        }
        let accent = if accent == TextAccentCommand::Tabbing {
            let Some(token) = self.pop_next_token(queue) else {
                return;
            };
            let selected = match &token.kind {
                TokenKind::Character { ch, .. } => TextAccentCommand::from_tabbing_selector(*ch),
                TokenKind::ControlSequence { .. } => None,
            };
            let Some(selected) = selected else {
                self.push_token_front(queue, token);
                return;
            };
            selected
        } else {
            accent
        };
        let Some(argument) = self.read_macro_argument(queue) else {
            return;
        };
        let argument_end_utf8 = self.last_token_end_utf8;
        let Some((base, consumed)) = self.read_accent_base(&argument, MAX_ACCENT_DEPTH) else {
            // The text of other macros is still better than no text.
            for token in argument.into_iter().rev() {
                self.push_token_front(queue, token);
            }
            return;
        };
        let rest = &argument[consumed..];
        let end_utf8 = if rest.is_empty() {
            argument_end_utf8
        } else {
            argument[consumed - 1].span.end as u32
        };
        let output_start = self.output.len();
        for ch in accent.compose(&base).chars() {
            self.capture_executed_text_character(ch, start_utf8, end_utf8);
            self.push_legacy_output_char(ch);
        }
        if base.is_empty() {
            // The `~` of an address is not a space in a reference.
            self.verbatim_output_ranges
                .push(output_start..self.output.len());
        }
        for token in rest.iter().rev() {
            self.push_token_front(queue, token.clone());
        }
    }

    /// Reads the text that an accent goes on and the number of its tokens.
    /// An argument without text gives empty text.
    fn read_accent_base(&self, tokens: &[Token], depth: usize) -> Option<(String, usize)> {
        let depth = depth.checked_sub(1)?;
        let mut open_groups = 0usize;
        for (index, token) in tokens.iter().enumerate() {
            let (base, consumed) = match &token.kind {
                TokenKind::Character {
                    catcode: CatCode::BeginGroup,
                    ..
                } => {
                    open_groups += 1;
                    continue;
                }
                TokenKind::Character {
                    catcode: CatCode::EndGroup,
                    ..
                } => {
                    open_groups = open_groups.checked_sub(1)?;
                    continue;
                }
                TokenKind::Character {
                    catcode: CatCode::Space,
                    ..
                } => continue,
                TokenKind::Character {
                    ch,
                    catcode: CatCode::Letter | CatCode::Other,
                } => (ch.to_string(), index + 1),
                TokenKind::Character { .. } => return None,
                TokenKind::ControlSequence { name } => {
                    let name = self.interner.resolve(*name)?;
                    match self.accent_argument_primitive(name)? {
                        Primitive::Relax => continue,
                        Primitive::TextSymbol(symbol) => {
                            (symbol.visible_text.to_string(), index + 1)
                        }
                        Primitive::TextAccent(accent) => {
                            let argument = &tokens[index + 1..];
                            let (base, consumed) = self.read_accent_base(argument, depth)?;
                            (accent.compose(&base), index + 1 + consumed)
                        }
                        _ => return None,
                    }
                }
            };
            let consumed_group_ends = tokens[consumed..]
                .iter()
                .take_while(|token| {
                    matches!(
                        token.kind,
                        TokenKind::Character {
                            catcode: CatCode::EndGroup,
                            ..
                        }
                    )
                })
                .count()
                .min(open_groups);
            // Text after the base in an inner group would lose its group.
            return (consumed_group_ends == open_groups)
                .then_some((base, consumed + consumed_group_ends));
        }
        Some((String::new(), tokens.len()))
    }

    fn accent_argument_primitive(&self, name: &str) -> Option<Primitive> {
        match self.lookup_meaning(name) {
            Some(Meaning::Primitive(primitive)) => Some(primitive),
            Some(_) => None,
            None => builtin_primitive(name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_verbatim::restore_verbatim_text;

    #[test]
    fn every_accent_name_selects_its_own_command() {
        for name in TextAccentCommand::NAMES {
            assert_eq!(
                TextAccentCommand::from_name(name).map(TextAccentCommand::name),
                Some(name)
            );
        }
    }

    #[test]
    fn source_accents_follow_tex_argument_rules() {
        for (source, expected) in [
            (r"\'e.", "é"),
            (r"\'{e}.", "é"),
            (r"\' e.", "é"),
            (r#"\"{\i}."#, "ï"),
            (r#"\"\i ."#, "ï"),
            (r"\c c.", "ç"),
            (r"\v{S}.", "Š"),
            (r"\H{o}.", "ő"),
            (r"\r{u}.", "ů"),
            (r"\k{a}.", "ą"),
            (r"\u\i .", "ĭ"),
            (r"\.{I}.", "İ"),
            (r"\.\i .", "i"),
            (r"\'\ae .", "æ\u{301}"),
            (r"\a'e.", "é"),
            (r"\a=o.", "ō"),
            // No glyph in Latin Extended-A.
            (r"\v{a}.", "a\u{30c}"),
            (r"\d{h}.", "h\u{323}"),
            (r"\'{\^e}.", "ê\u{301}"),
            (r"\'{ea}.", "éa"),
            (r"\t{oo}.", "o\u{361}o"),
            (r"\~{}.", "~"),
            (r"\^{}.", "^"),
            (r#"\"{}."#, "\u{a8}"),
        ] {
            let (text, after) = read_source_text_accent(source, 0).expect(source);
            assert_eq!(
                (text.as_str(), &source[after..]),
                (expected, "."),
                "{source}"
            );
        }
        for source in [
            r"\'",
            r"\'\foo",
            r"\'$x$",
            r"\cc",
            r"\a e",
            "\\'\n\ne",
            r"\'{\'{\'{\'{\'{e}}}}}",
        ] {
            assert_eq!(read_source_text_accent(source, 0), None, "{source}");
        }
    }

    #[test]
    fn source_letters_leave_math_and_escapes() {
        for (source, expected) in [
            (
                r#"Erd\H{o}s $\c x$ na\"\i ve \(\d x\) \d x"#,
                Some(r"Erdős $\c x$ naïve \(\d x\) x̣"),
            ),
            (r"Stra{\ss}e M\o ller", Some("Stra{ß}e Møller")),
            (r"/\~{}home~x", Some("/~home~x")),
            (r"a\\'e", None),
            (r"\ensuremath{\c x}", None),
            (r"\$\'e\$", Some(r"\$é\$")),
            (
                r"\d x\begin{align*}\d x\end{align*}\d x",
                Some(r"x̣\begin{align*}\d x\end{align*}x̣"),
            ),
        ] {
            assert_eq!(
                compose_source_text_letters(source).map(restore_verbatim_text),
                expected.map(str::to_string),
                "{source}"
            );
        }
    }

    #[test]
    fn definitions_of_accent_names_are_found() {
        for (source, expected) in [
            (r"\def\d{D}", Some("d")),
            (r"\renewcommand*{\c}[1]{#1}", Some("c")),
            (r"\let\v\vec", Some("v")),
            (r"\providecommand{\v}{x}", None),
            // An error in LaTeX, which keeps the accent.
            (r"\newcommand{\v}{x}", None),
            (r"\def\dd{D}", None),
        ] {
            let mut index = 1;
            let command = scan_latex_command(source, &mut index);
            assert_eq!(
                redefined_source_text_accent(source, command, index),
                expected,
                "{source}"
            );
        }
    }

    #[test]
    fn tab_commands_and_redefined_names_are_not_accents() {
        let blank = |source: &str, environment: &str, redefined: &[&str]| {
            let redefined = redefined.iter().map(ToString::to_string).collect();
            blank_false_accents(source, environment, &redefined)
        };
        assert_eq!(
            blank(r"a\=e \\ \> \a'e", "tabbing", &[]).as_deref(),
            Some(r"a  e \\    \a'e")
        );
        assert_eq!(
            blank(r"\'e\begin{tabbing}\'e\end{tabbing}\'e", "figure", &[]).as_deref(),
            Some(r"\'e\begin{tabbing}  e\end{tabbing}\'e")
        );
        assert_eq!(
            blank(r"\d quark\\d \c c", "Enumerate", &["d"]).as_deref(),
            Some(r"   quark\\d \c c")
        );
        assert_eq!(blank(r"\'e", "figure", &[]), None);
    }
}
