//! Styles: `.ist` and `.gst` files.

use crate::page::Precedence;
use crate::report::{Report, Severity};
use crate::source::{Source, is_white};

/// Longest name and longest string of a style.
const MAX_STRING: usize = 2048;

#[derive(Debug, Clone)]
pub struct Style {
    pub keyword: Vec<u8>,
    pub arg_open: u8,
    pub arg_close: u8,
    pub actual: u8,
    pub encap: u8,
    pub level: u8,
    pub quote: u8,
    pub escape: u8,
    pub range_open: u8,
    pub range_close: u8,
    pub page_compositor: Vec<u8>,
    pub page_precedence: Precedence,

    pub preamble: Vec<u8>,
    pub postamble: Vec<u8>,
    pub setpage_prefix: Vec<u8>,
    pub setpage_suffix: Vec<u8>,
    /// MakeIndex uses one line count for both parts of the page counter.
    pub setpage_lines: usize,
    pub group_skip: Vec<u8>,
    pub headings_flag: i32,
    pub heading_prefix: Vec<u8>,
    pub heading_suffix: Vec<u8>,
    pub symhead_positive: Vec<u8>,
    pub symhead_negative: Vec<u8>,
    pub numhead_positive: Vec<u8>,
    pub numhead_negative: Vec<u8>,
    /// `item_0`, `item_1` and `item_2`.
    pub item: [Vec<u8>; 3],
    pub item_01: Vec<u8>,
    pub item_x1: Vec<u8>,
    pub item_12: Vec<u8>,
    pub item_x2: Vec<u8>,
    pub delim: [Vec<u8>; 3],
    pub delim_n: Vec<u8>,
    pub delim_r: Vec<u8>,
    pub delim_t: Vec<u8>,
    pub encap_prefix: Vec<u8>,
    pub encap_infix: Vec<u8>,
    pub encap_suffix: Vec<u8>,
    pub line_max: i32,
    pub indent_space: Vec<u8>,
    pub indent_length: i32,
    pub suffix_2p: Vec<u8>,
    pub suffix_3p: Vec<u8>,
    pub suffix_mp: Vec<u8>,
}

impl Default for Style {
    fn default() -> Self {
        let text = |text: &str| text.as_bytes().to_vec();
        Self {
            keyword: text("\\indexentry"),
            arg_open: b'{',
            arg_close: b'}',
            actual: b'@',
            encap: b'|',
            level: b'!',
            quote: b'"',
            escape: b'\\',
            range_open: b'(',
            range_close: b')',
            page_compositor: text("-"),
            page_precedence: Precedence::default(),
            preamble: text("\\begin{theindex}\n"),
            postamble: text("\n\n\\end{theindex}\n"),
            setpage_prefix: text("\n  \\setcounter{page}{"),
            setpage_suffix: text("}\n"),
            setpage_lines: 2,
            group_skip: text("\n\n  \\indexspace\n"),
            headings_flag: 0,
            heading_prefix: Vec::new(),
            heading_suffix: Vec::new(),
            symhead_positive: text("Symbols"),
            symhead_negative: text("symbols"),
            numhead_positive: text("Numbers"),
            numhead_negative: text("numbers"),
            item: ["\n  \\item ", "\n    \\subitem ", "\n      \\subsubitem "].map(text),
            item_01: text("\n    \\subitem "),
            item_x1: text("\n    \\subitem "),
            item_12: text("\n      \\subsubitem "),
            item_x2: text("\n      \\subsubitem "),
            delim: [", "; 3].map(text),
            delim_n: text(", "),
            delim_r: text("--"),
            delim_t: Vec::new(),
            encap_prefix: text("\\"),
            encap_infix: text("{"),
            encap_suffix: text("}"),
            line_max: 72,
            indent_space: text("\t\t"),
            indent_length: 16,
            suffix_2p: Vec::new(),
            suffix_3p: Vec::new(),
            suffix_mp: Vec::new(),
        }
    }
}

/// The place for the value of a key.
enum Slot<'a> {
    Char(&'a mut u8),
    Text(&'a mut Vec<u8>),
    SetPage(&'a mut Vec<u8>),
    Number(&'a mut i32),
    LineMax,
    IndentLength,
    Precedence,
}

impl Style {
    fn slot(&mut self, key: &str) -> Option<Slot<'_>> {
        use Slot::{Char, Number, Text};
        let [item_0, item_1, item_2] = &mut self.item;
        let [delim_0, delim_1, delim_2] = &mut self.delim;
        Some(match key {
            "keyword" => Text(&mut self.keyword),
            "arg_open" => Char(&mut self.arg_open),
            "arg_close" => Char(&mut self.arg_close),
            "actual" => Char(&mut self.actual),
            "encap" => Char(&mut self.encap),
            "level" => Char(&mut self.level),
            "quote" => Char(&mut self.quote),
            "escape" => Char(&mut self.escape),
            "range_open" => Char(&mut self.range_open),
            "range_close" => Char(&mut self.range_close),
            "page_compositor" => Text(&mut self.page_compositor),
            "page_precedence" => Slot::Precedence,
            "preamble" => Text(&mut self.preamble),
            "postamble" => Text(&mut self.postamble),
            "setpage_prefix" => Slot::SetPage(&mut self.setpage_prefix),
            "setpage_suffix" => Slot::SetPage(&mut self.setpage_suffix),
            "group_skip" => Text(&mut self.group_skip),
            "headings_flag" => Number(&mut self.headings_flag),
            "heading_prefix" => Text(&mut self.heading_prefix),
            "heading_suffix" => Text(&mut self.heading_suffix),
            "symhead_positive" => Text(&mut self.symhead_positive),
            "symhead_negative" => Text(&mut self.symhead_negative),
            "numhead_positive" => Text(&mut self.numhead_positive),
            "numhead_negative" => Text(&mut self.numhead_negative),
            "item_0" => Text(item_0),
            "item_1" => Text(item_1),
            "item_2" => Text(item_2),
            "item_01" => Text(&mut self.item_01),
            "item_x1" => Text(&mut self.item_x1),
            "item_12" => Text(&mut self.item_12),
            "item_x2" => Text(&mut self.item_x2),
            "delim_0" => Text(delim_0),
            "delim_1" => Text(delim_1),
            "delim_2" => Text(delim_2),
            "delim_n" => Text(&mut self.delim_n),
            "delim_r" => Text(&mut self.delim_r),
            "delim_t" => Text(&mut self.delim_t),
            "encap_prefix" => Text(&mut self.encap_prefix),
            "encap_infix" => Text(&mut self.encap_infix),
            "encap_suffix" => Text(&mut self.encap_suffix),
            "line_max" => Slot::LineMax,
            "indent_space" => Text(&mut self.indent_space),
            "indent_length" => Slot::IndentLength,
            "suffix_2p" => Text(&mut self.suffix_2p),
            "suffix_3p" => Text(&mut self.suffix_3p),
            "suffix_mp" => Text(&mut self.suffix_mp),
            _ => return None,
        })
    }

    /// Reads a style file. What it does not mention stays.
    pub fn read(&mut self, name: &str, data: &[u8], report: &mut Report) {
        report.print(format!("Scanning style file {name}").as_bytes());
        // CRLF is a single line end, also inside quoted attributes. A lone
        // carriage return is data, even in the middle of a specifier.
        let normalized;
        let data = if data.windows(2).any(|pair| pair == b"\r\n") {
            normalized = data
                .iter()
                .enumerate()
                .filter_map(|(i, &b)| (b != b'\r' || data.get(i + 1) != Some(&b'\n')).then_some(b))
                .collect::<Vec<_>>();
            normalized.as_slice()
        } else {
            data
        };
        let mut scanner = Scanner {
            name,
            source: Source::new(data),
            report,
            errors: 0,
            precedence: None,
        };
        let mut keys = 0;
        while let Some(mut key) = scanner.word() {
            keys += 1;
            key.make_ascii_lowercase();
            scanner.value(self, &key);
        }
        scanner.check(self);
        let errors = scanner.errors;
        let summary = format!(
            "done ({} attributes redefined, {errors} ignored).\n",
            keys - errors
        );
        report.print(summary.as_bytes());
    }
}

struct Scanner<'a> {
    name: &'a str,
    source: Source<'a>,
    report: &'a mut Report,
    errors: i32,
    precedence: Option<Vec<u8>>,
}

impl Scanner<'_> {
    fn error(&mut self, text: &[u8]) {
        self.errors += 1;
        let line = self.source.line;
        let place = Some((self.name, line));
        self.report.note(Severity::Error, text, place);
        let head = format!(
            "** Input style error (file = {}, line = {line}):",
            self.name
        );
        self.report.message(&head, text);
    }

    /// An error after which the rest of the line does not count.
    fn error_and_skip(&mut self, text: &[u8]) {
        self.source.skip_line();
        self.error(text);
    }

    /// Goes over white space and comments. False at the end of the file.
    fn skip_white(&mut self) -> bool {
        while let Some(byte) = self.source.peek() {
            match byte {
                b'%' => self.source.skip_line(),
                _ if is_white(byte) => self.source.advance(),
                _ => return true,
            }
        }
        false
    }

    fn word(&mut self) -> Option<Vec<u8>> {
        if !self.skip_white() {
            return None;
        }
        let word = self.source.take_until(is_white).to_vec();
        if self.source.peek().is_none() {
            self.error(
                &[
                    b"No attribute for specifier ",
                    &word[..],
                    b" (premature EOF)\n",
                ]
                .concat(),
            );
        }
        self.source.next();
        Some(word)
    }

    fn value(&mut self, style: &mut Style, key: &[u8]) {
        let Some(slot) = std::str::from_utf8(key).ok().and_then(|s| style.slot(s)) else {
            // MakeIndex looks for the value, even across blank lines, before
            // skipping through the line end. A comment here is itself a value.
            self.source.take_until(|byte| !is_white(byte));
            self.error_and_skip(&[b"Unknown specifier ", key, b".\n"].concat());
            return;
        };
        self.source.take_until(|byte| !is_white(byte));
        // A comment instead of a quoted attribute keeps its old value.
        // The assignment still counts. The next line starts a new key.
        if self.source.peek() == Some(b'%')
            && matches!(
                slot,
                Slot::Char(_) | Slot::Text(_) | Slot::SetPage(_) | Slot::Precedence
            )
        {
            self.report.dot();
            return;
        }
        let is_good = match slot {
            Slot::Char(place) => self.char().map(|value| *place = value).is_some(),
            Slot::Text(place) => self.text().map(|value| *place = value).is_some(),
            Slot::SetPage(place) => {
                let Some(value) = self.text() else {
                    return;
                };
                *place = value;
                style.setpage_lines = place.iter().filter(|&&byte| byte == b'\n').count();
                true
            }
            Slot::Number(place) => {
                if let Some(value) = self.number() {
                    *place = value;
                }
                true
            }
            Slot::LineMax => {
                let value = self.number().unwrap_or(0);
                match value > 0 {
                    true => style.line_max = value,
                    false => {
                        self.error(format!("line_max must be positive (got {value})").as_bytes());
                    }
                }
                value > 0
            }
            Slot::IndentLength => {
                let value = self.number().unwrap_or(0);
                match value >= 0 {
                    true => style.indent_length = value,
                    false => {
                        let text = format!("indent_length must be nonnegative (got {value})");
                        self.error(text.as_bytes());
                    }
                }
                value >= 0
            }
            Slot::Precedence => {
                let Some(value) = self.text() else {
                    return;
                };
                self.precedence = Some(value);
                true
            }
        };
        if is_good {
            self.report.dot();
        }
    }

    /// Looks at what depends on more than one key, at the end of the file.
    fn check(&mut self, style: &mut Style) {
        // A style without this key has other offsets than no style.
        let precedence = self.precedence.take().unwrap_or(b"rnaRA".to_vec());
        if let Err(text) = style.page_precedence.set(&precedence) {
            self.error_and_skip(&text);
        }
        if style.quote == style.escape {
            let text = [
                b"Quote and escape symbols must be distinct (both `",
                &[style.quote][..],
                b"' now).\n",
            ];
            self.error(&text.concat());
            // The default pair also applies to the check of German order.
            style.quote = b'"';
            style.escape = b'\\';
        }
    }

    fn number(&mut self) -> Option<i32> {
        let is_negative = self.source.peek() == Some(b'-');
        if matches!(self.source.peek(), Some(b'-' | b'+')) {
            self.source.advance();
        }
        let digits = self.source.take_until(|byte| !byte.is_ascii_digit());
        if digits.is_empty() {
            return None;
        }
        let value = digits.iter().fold(0i32, |value, digit| {
            value.wrapping_mul(10).wrapping_add(i32::from(digit - b'0'))
        });
        Some(if is_negative {
            value.wrapping_neg()
        } else {
            value
        })
    }

    fn open(&mut self, delimiter: u8) -> bool {
        let found = self.source.peek() == Some(delimiter);
        match found {
            true => self.source.advance(),
            false => self.error_and_skip(b"No opening delimiter.\n"),
        }
        found
    }

    fn char(&mut self) -> Option<u8> {
        if !self.open(b'\'') {
            return None;
        }
        if self.source.is_line_end() {
            if self.source.peek().is_some() {
                self.source.skip_line();
            }
            self.error(b"No character (premature EOF).\n");
            return None;
        }
        let mut value = self.source.next();
        if value == Some(b'\'') {
            self.error_and_skip(b"Premature closing delimiter.\n");
            return None;
        }
        if value == Some(b'\\') {
            value = self.source.next();
        }
        // A line end at this place does not count.
        let line = self.source.line;
        let end = self.source.next();
        self.source.line = line;
        if end != Some(b'\'') {
            self.error(b"No closing delimiter or too many letters.\n");
            return None;
        }
        value
    }

    fn text(&mut self) -> Option<Vec<u8>> {
        if !self.open(b'"') {
            return None;
        }
        let mut text = Vec::new();
        loop {
            let byte = match self.source.next() {
                Some(b'"') => return Some(text),
                Some(b'\\') => match self.source.next() {
                    Some(b'n') => Some(b'\n'),
                    Some(b't') => Some(b'\t'),
                    byte => byte,
                },
                byte => byte,
            };
            let Some(byte) = byte else {
                self.error(&[b"No closing delimiter in ", &text[..], b".\n"].concat());
                return None;
            };
            text.push(byte);
            if text.len() > MAX_STRING {
                let end = format!(" too long (max {MAX_STRING}).\n");
                let text = [b"Attribute string ", &text[..], end.as_bytes()];
                self.error_and_skip(&text.concat());
                return None;
            }
        }
    }
}
