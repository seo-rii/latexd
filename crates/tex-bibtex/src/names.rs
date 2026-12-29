//! Lists of names, and the function `format.name$`.
//!
//! A list has names with ` and ` between them. A name has the parts First, von, Last
//! and Jr, and is written as `First von Last`, `von Last, First` or
//! `von Last, Jr, First`.

use std::ops::Range;

use crate::Severity;
use crate::chars;
use crate::strings::{Piece, Pieces};

/// Takes the parts of a message.
pub type Report<'a> = dyn FnMut(Severity, &[&[u8]]) + 'a;

pub fn report_unbalanced(text: &[u8], report: &mut Report<'_>) {
    let end = b"\" isn't a brace-balanced string";
    report(Severity::Warning, &[b"\"", text, end]);
}

/// True if ` and ` begins here. Its last space can begin the next one.
fn is_and(text: &[u8]) -> bool {
    let white = |byte: &u8| chars::is_white(*byte);
    matches!(text, [first, word @ .., last]
    if white(first) && word.len() >= 3 && {
        let after = word.get(3).unwrap_or(last);
        word[..3].eq_ignore_ascii_case(b"and") && white(after)
    })
}

/// Finds the names in a list one after the other. It can go on later, so that a style
/// that formats all names of a long list does not begin each time at the start.
#[derive(Clone, Default)]
pub struct Search {
    /// The last name that was found, and its number.
    name: Range<usize>,
    number: i32,
    /// How far the list has been read.
    at: usize,
    depth: usize,
    stray: usize,
}

impl Search {
    /// Goes to a name, or to the last one if there are not so many. Returns the number
    /// of bytes that this took.
    pub fn go_to(&mut self, number: i32, list: &[u8]) -> usize {
        if self.number > number {
            *self = Self::default();
        }
        let start = self.at;
        while self.number < number
            && let Some(name) = self.next(list)
        {
            self.name = name;
            self.number += 1;
        }
        self.at - start
    }

    pub fn name_length(&self) -> usize {
        self.name.len()
    }

    fn unbalanced(&self) -> usize {
        self.stray + usize::from(self.depth > 0)
    }

    fn next(&mut self, text: &[u8]) -> Option<Range<usize>> {
        let start = self.at;
        if start >= text.len() {
            return None;
        }
        while let Some(&byte) = text.get(self.at) {
            if self.depth == 0 && is_and(&text[self.at..]) {
                let end = self.at;
                self.at += 4;
                return Some(start..end);
            }
            match byte {
                b'{' => self.depth += 1,
                b'}' if self.depth == 0 => self.stray += 1,
                b'}' => self.depth -= 1,
                _ => {}
            }
            self.at += 1;
        }
        Some(start..self.at)
    }
}

/// The number of names, and how often the braces do not match.
pub fn count_names(list: &[u8]) -> (i32, usize) {
    let mut names = Search::default();
    names.go_to(i32::MAX, list);
    (names.number, names.unbalanced())
}

/// A word of a name, and what separates it from the word before.
#[derive(Clone)]
struct Word {
    text: Vec<u8>,
    before: u8,
}

/// The words of a name and which of them belong to which part.
#[derive(Default)]
struct Name {
    words: Vec<Word>,
    first: Range<usize>,
    von: Range<usize>,
    last: Range<usize>,
    junior: Range<usize>,
    /// There is nothing before the first comma. BibTeX formats von and Last then as if
    /// they had words without text.
    comma_first: bool,
}

/// Splits a name into words. Also returns the numbers of the words that follow a comma,
/// and the number of braces that are open after the last word.
/// `unclosed` is the number of braces that are open at the end of the name. For BibTeX
/// they are open at its start as well, but it sees this only in the first group.
/// `separators` has what was before each word of the names so far. It stays for a word
/// after a comma that is one too many.
fn split_words(
    name: &[u8],
    unclosed: usize,
    separators: &mut Vec<u8>,
    number: i32,
    list: &[u8],
    report: &mut Report<'_>,
) -> (Vec<Word>, Vec<usize>, usize) {
    let mut error = |before: &str, after: &str, end: &[u8]| {
        let start = format!("{before} {number} {after} \"");
        report(Severity::Error, &[start.as_bytes(), list, end]);
    };
    let is_gap = |byte: u8| chars::is_white(byte) || chars::is_separator(byte);
    let mut name = name;
    while let [rest @ .., last] = name
        && (is_gap(*last) || *last == b',')
    {
        if *last == b',' {
            error("Name", "in", b"\" has a comma at the end");
        }
        name = rest;
    }
    let mut words: Vec<Word> = Vec::new();
    let mut commas = Vec::new();
    let mut in_word = false;
    let mut in_group = false;
    let mut depth = unclosed;
    for &byte in name {
        if !in_group && (is_gap(byte) || byte == b',') {
            let extra = byte == b',' && commas.len() == 2;
            if extra {
                error("Too many commas in name", "of", b"\"");
            } else if byte == b',' {
                commas.push(words.len());
            }
            if !extra && (in_word || byte == b',') {
                set_separator(separators, words.len(), byte);
            }
            in_word = false;
            continue;
        }
        if !in_word {
            in_word = true;
            words.push(Word {
                text: Vec::new(),
                before: separators.get(words.len()).copied().unwrap_or(b' '),
            });
        }
        match byte {
            b'{' => {
                in_group = true;
                depth += 1;
            }
            b'}' if in_group => {
                depth -= 1;
                in_group = depth > 0;
            }
            b'}' => {
                error("Name", "of", b"\" isn't brace balanced");
                continue;
            }
            _ => {}
        }
        if let Some(word) = words.last_mut() {
            word.text.push(byte);
        }
    }
    (words, commas, depth)
}

fn set_separator(separators: &mut Vec<u8>, word: usize, byte: u8) {
    if separators.len() <= word {
        separators.resize(word + 1, b' ');
    }
    separators[word] = byte;
}

/// True if the first letter outside of braces is lower case. Special characters count.
fn is_von(word: &[u8]) -> bool {
    for piece in Pieces::new(word) {
        match piece {
            Piece::Char(byte, 0) if byte.is_ascii_alphabetic() => return byte.is_ascii_lowercase(),
            Piece::Special(range, _) => return is_lower_special(&word[range]),
            _ => {}
        }
    }
    false
}

fn is_lower_special(special: &[u8]) -> bool {
    let name = &special[2..];
    let letters = name.iter().take_while(|byte| byte.is_ascii_alphabetic());
    let (name, rest) = name.split_at(letters.count());
    match name {
        b"i" | b"j" | b"o" | b"l" | b"oe" | b"ae" | b"aa" | b"ss" => return true,
        b"O" | b"L" | b"OE" | b"AE" | b"AA" => return false,
        _ => {}
    }
    let letter = rest.iter().find(|byte| byte.is_ascii_alphabetic());
    letter.is_some_and(u8::is_ascii_lowercase)
}

impl Name {
    fn new(words: Vec<Word>, commas: &[usize]) -> Self {
        let count = words.len();
        let mut name = Self {
            words,
            ..Self::default()
        };
        match *commas {
            [] => {
                let end = count.saturating_sub(1);
                let von = (0..end).find(|&index| is_von(&name.words[index].text));
                if let Some(von) = von {
                    name.first = 0..von;
                    name.split_von_last(von..count);
                } else {
                    // Words with a hyphen between them stay together.
                    let mut last = end;
                    while last > 0 && name.words[last].before == b'-' {
                        last -= 1;
                    }
                    name.first = 0..last;
                    name.last = last..count;
                }
            }
            [first] => {
                name.comma_first = first == 0;
                name.split_von_last(0..first);
                name.first = first..count;
            }
            [junior, first, ..] => {
                name.comma_first = junior == 0;
                name.split_von_last(0..junior);
                name.junior = junior..first;
                name.first = first..count;
            }
        }
        name
    }

    fn split_von_last(&mut self, words: Range<usize>) {
        let end = words.end.saturating_sub(1).max(words.start);
        let last = (words.start..end)
            .rev()
            .find(|&index| is_von(&self.words[index].text))
            .map_or(words.start, |index| index + 1);
        self.von = words.start..last;
        self.last = last..words.end;
    }

    fn part(&self, letter: u8) -> &[Word] {
        let range = match letter.to_ascii_lowercase() {
            b'f' => &self.first,
            b'v' => &self.von,
            b'l' => &self.last,
            _ => &self.junior,
        };
        &self.words[range.clone()]
    }
}

/// Formats name `number` of a list, which `names` has looked for. Returns what there is
/// even if there are problems. `separators` is for the next call.
pub fn format_name(
    list: &[u8],
    number: i32,
    names: &Search,
    format: &[u8],
    separators: &mut Vec<u8>,
    report: &mut Report<'_>,
) -> Vec<u8> {
    for _ in 0..names.unbalanced() {
        report_unbalanced(list, report);
    }
    if names.number < number {
        let start = match number {
            1 => "There is no name in \"".to_owned(),
            _ => format!("There aren't {number} names in \""),
        };
        report(Severity::Error, &[start.as_bytes(), list, b"\""]);
    }
    let name = &list[names.name.clone()];
    let (words, commas, mut depth) =
        split_words(name, names.depth, separators, number, list, report);
    let name = Name::new(words, &commas);
    let mut result = Vec::new();
    let mut rest = format;
    while let Some((&byte, after)) = rest.split_first() {
        match byte {
            b'{' => {
                let end = closing_brace(after);
                let group = Group::parse(&after[..end], format, report);
                if end == after.len() {
                    report_unbalanced(format, report);
                    break;
                }
                if let Some(group) = group {
                    group.format(&name, &mut depth, &mut result);
                }
                rest = &after[end + 1..];
                continue;
            }
            b'}' => report_unbalanced(format, report),
            _ => result.push(byte),
        }
        rest = after;
    }
    result
}

/// Where the brace is that ends a group, or the length of the text.
fn closing_brace(text: &[u8]) -> usize {
    let mut depth = 0;
    for (index, byte) in text.iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' if depth == 0 => return index,
            b'}' => depth -= 1,
            _ => {}
        }
    }
    text.len()
}

/// A `{...}` of a format: text around the letters that stand for a part of the name.
struct Group<'a> {
    before: &'a [u8],
    /// `f`, `v`, `l` or `j`, or nothing.
    letter: Option<u8>,
    /// The letter is there twice.
    full: bool,
    /// What goes between the words.
    between: Option<&'a [u8]>,
    after: &'a [u8],
}

impl<'a> Group<'a> {
    fn parse(text: &'a [u8], format: &[u8], report: &mut Report<'_>) -> Option<Self> {
        let mut group = Self {
            before: text,
            letter: None,
            full: false,
            between: None,
            after: &[],
        };
        let mut good = true;
        let mut depth = 0;
        let mut at = 0;
        while let Some(&byte) = text.get(at) {
            let start = at;
            at += 1;
            match byte {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ if depth > 0 || !chars::is_letter(byte) => {}
                _ => {
                    let lower = byte.to_ascii_lowercase();
                    if !good || group.letter.is_some() || !b"fvlj".contains(&lower) {
                        good = false;
                        let start = b"The format string \"";
                        let end = b"\" has an illegal brace-level-1 letter";
                        report(Severity::Error, &[&start[..], format, end]);
                        continue;
                    }
                    group.letter = Some(lower);
                    group.before = &text[..start];
                    if text
                        .get(at)
                        .is_some_and(|next| next.eq_ignore_ascii_case(&byte))
                    {
                        group.full = true;
                        at += 1;
                    }
                    if text.get(at) == Some(&b'{') {
                        let end = at + 1 + closing_brace(&text[at + 1..]);
                        group.between = Some(&text[at + 1..end.min(text.len())]);
                        at = (end + 1).min(text.len());
                    }
                    group.after = &text[at..];
                }
            }
        }
        good.then_some(group)
    }

    fn format(&self, name: &Name, depth: &mut usize, result: &mut Vec<u8>) {
        let start = result.len();
        let Some(letter) = self.letter else {
            result.extend_from_slice(self.before);
            adjust_tie(result, start, depth);
            return;
        };
        let words = name.part(letter);
        if words.is_empty() && !(name.comma_first && matches!(letter, b'v' | b'l')) {
            return;
        }
        let mut short = true;
        result.extend_from_slice(self.before);
        for (index, word) in words.iter().enumerate() {
            match self.full {
                true => result.extend_from_slice(&word.text),
                false => result.extend_from_slice(initial(&word.text)),
            }
            let Some(next) = words.get(index + 1) else {
                break;
            };
            if let Some(between) = self.between {
                result.extend_from_slice(between);
                continue;
            }
            if !self.full {
                result.push(b'.');
            }
            short = short && is_short(&result[start..], depth);
            result.push(if chars::is_separator(next.before) {
                next.before
            } else if short || index + 2 == words.len() {
                b'~'
            } else {
                b' '
            });
        }
        result.extend_from_slice(self.after);
        adjust_tie(result, start, depth);
    }
}

/// One tie at the end of a group is a proposal, two are an order. It does not matter
/// where they are from: the text before the group can have the first one.
fn adjust_tie(result: &mut Vec<u8>, start: usize, depth: &mut usize) {
    if !result.ends_with(b"~") {
        return;
    }
    result.pop();
    if !result.ends_with(b"~") {
        let tie = is_short(result.get(start..).unwrap_or_default(), depth);
        result.push(if tie { b'~' } else { b' ' });
    }
}

/// Texts of one or two characters should not be alone at the end of a line. Here braces
/// count, too.
///
/// `depth` is the number of open braces. BibTeX does not reset it after it has read a part
/// of a text, and then `{\'e}` counts as several characters.
fn is_short(text: &[u8], depth: &mut usize) -> bool {
    let mut count = 0;
    let mut at = 0;
    while let Some(&byte) = text.get(at)
        && count < 3
    {
        count += 1;
        at += 1;
        match byte {
            b'{' => *depth += 1,
            b'}' => *depth = depth.saturating_sub(1),
            _ => {}
        }
        if byte == b'{' && *depth == 1 && text.get(at) == Some(&b'\\') {
            at = end_of_group(text, at, depth);
        }
    }
    count < 3
}

/// The place behind the `}` with which `depth` gets zero.
fn end_of_group(text: &[u8], mut at: usize, depth: &mut usize) -> usize {
    while let Some(byte) = text.get(at)
        && *depth > 0
    {
        match byte {
            b'{' => *depth += 1,
            b'}' => *depth -= 1,
            _ => {}
        }
        at += 1;
    }
    at
}

/// The first letter of a word, or its first special character. Here this can also be in
/// braces.
fn initial(word: &[u8]) -> &[u8] {
    for (at, &byte) in word.iter().enumerate() {
        if chars::is_letter(byte) {
            return &word[at..=at];
        }
        if word[at..].starts_with(b"{\\") {
            return &word[at..end_of_group(word, at + 1, &mut 1)];
        }
    }
    &[]
}
