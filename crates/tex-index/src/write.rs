//! Writes the index.

use std::borrow::Cow;

use crate::entry::{DOT, Entry, LEVELS, Range};
use crate::options::Options;
use crate::order::{Group, without_umlauts};
use crate::report::{Dots, Report, Severity};
use crate::style::Style;

/// Pages that follow each other, or a range of the document.
struct Run<'a> {
    first: &'a Entry,
    last: &'a Entry,
    encap: &'a [u8],
    /// Written as a range even if there are only two pages.
    is_explicit: bool,
}

pub struct Writer<'a> {
    pub style: &'a Style,
    pub options: &'a Options,
    pub report: &'a mut Report,
    /// Names of the index files and of the output, for the transcript.
    pub names: &'a [String],
    pub output_name: &'a str,
    pub limit: usize,
    out: Vec<u8>,
    /// Line ends in `out`.
    lines: usize,
    /// Bytes since the start of the item or the last line break.
    column: usize,
    warnings: usize,
    /// The opening of a range that has no end yet.
    open: Option<&'a Entry>,
    run: Option<Run<'a>>,
    /// The current item has page numbers.
    has_pages: bool,
    /// The current item has more than one entry.
    is_repeated: bool,
}

impl<'a> Writer<'a> {
    pub fn new(
        style: &'a Style,
        options: &'a Options,
        report: &'a mut Report,
        names: &'a [String],
        output_name: &'a str,
        limit: usize,
    ) -> Self {
        Self {
            style,
            options,
            report,
            names,
            output_name,
            limit,
            out: Vec::new(),
            lines: 0,
            column: 0,
            warnings: 0,
            open: None,
            run: None,
            has_pages: false,
            is_repeated: false,
        }
    }

    fn put(&mut self, text: &[u8]) {
        if self.out.len().saturating_add(text.len()) > self.limit {
            return;
        }
        self.lines += text.iter().filter(|&&byte| byte == b'\n').count();
        self.column += text.len();
        self.out.extend_from_slice(text);
    }

    /// Writes a text whose line ends MakeIndex does not count.
    fn put_quietly(&mut self, text: &[u8]) {
        let lines = self.lines;
        self.put(text);
        self.lines = lines;
    }

    fn warn(&mut self, entry: &Entry, text: &[u8]) {
        self.warnings += 1;
        let name = &self.names[entry.file];
        self.report
            .note(Severity::Warning, text, Some((name, entry.line)));
        let head = format!(
            "## Warning (input = {name}, line = {}; output = {}, line = {}):",
            entry.line,
            self.output_name,
            self.lines + 1
        );
        self.report.message(&head, text);
    }

    /// Writes the index for sorted entries. `start_page` is the number for the counter.
    pub fn write(mut self, entries: &'a [Entry], start_page: Option<&[u8]>) -> Vec<u8> {
        let head = format!("Generating output file {}...", self.output_name);
        self.report.print(head.as_bytes());
        let style = self.style;
        self.put(&style.preamble);
        if let Some(page) = start_page {
            self.put_quietly(&style.setpage_prefix);
            self.put_quietly(page);
            self.put_quietly(&style.setpage_suffix);
            self.lines += style.setpage_lines;
        }
        let mut dots = Dots::new(DOT);
        let mut last: Option<&Entry> = None;
        for entry in entries {
            match last {
                Some(last) if same_levels(last, entry) == LEVELS => {
                    self.is_repeated = true;
                    self.add(last, entry);
                }
                _ => {
                    self.finish_item(last);
                    self.start_item(last, entry);
                    self.is_repeated = false;
                    self.first(entry);
                }
            }
            dots.step(self.report);
            last = Some(entry);
        }
        self.finish_item(None);
        self.put(&style.postamble);
        let summary = format!(
            "done ({} lines written, {} warning{}).\n",
            self.lines,
            self.warnings,
            if self.warnings == 1 { "" } else { "s" }
        );
        self.report.print(summary.as_bytes());
        self.out
    }

    /// Writes the commands and texts of the levels that are new.
    fn start_item(&mut self, last: Option<&Entry>, entry: &Entry) {
        let style = self.style;
        let same = last.map_or(0, |last| same_levels(last, entry));
        let new_group = same == 0 && self.start_group(last, entry);
        for level in same..LEVELS {
            if level > 0 && entry.key[level].is_empty() {
                break;
            }
            // The first level below one with page numbers. MakeIndex does not see it as one
            // if there was more than one entry for these pages.
            let is_first = !self.is_repeated && last.is_some_and(|last| last.key[level].is_empty());
            let command = match (level, level == same) {
                (0, _) => &style.item[0],
                (1, false) => &style.item_x1,
                (1, true) if is_first => &style.item_01,
                (2, false) => &style.item_x2,
                (2, true) if is_first => &style.item_12,
                _ => &style.item[level],
            };
            // The previous item's terminator belongs to the next line for
            // wrapping. A group boundary or an intervening level clears it.
            self.column = if !new_group && level == same {
                style.delim_t.len()
            } else {
                0
            };
            self.put(command);
            self.put(entry.text(level));
        }
        self.has_pages = false;
    }

    /// Start a new group if necessary, even when the style has no headings.
    fn start_group(&mut self, last: Option<&Entry>, entry: &Entry) -> bool {
        let style = self.style;
        let start = |entry: &Entry| {
            let key = match self.options.german {
                true => without_umlauts(&entry.key[0]),
                false => Cow::Borrowed(&entry.key[0][..]),
            };
            let letter = key.first().copied().unwrap_or_default();
            (Group::of(&key), letter)
        };
        let (group, letter) = start(entry);
        if let Some(last) = last {
            let (before, letter_before) = start(last);
            let is_same = match (before, group) {
                (_, Group::Letter) if self.options.case_sensitive_groups => letter_before == letter,
                (_, Group::Letter) => letter_before.eq_ignore_ascii_case(&letter),
                (Group::Number(_), Group::Number(_)) => true,
                (Group::Letter, Group::Number(n)) if n < 0 => !self.options.german,
                (Group::Symbol | Group::Mixed, Group::Symbol | Group::Mixed) => true,
                _ => before == group,
            };
            if is_same {
                return false;
            }
            self.put(&style.group_skip);
        }
        let is_positive = style.headings_flag > 0;
        if style.headings_flag == 0 {
            return true;
        }
        self.put(&style.heading_prefix);
        match (group, is_positive) {
            (Group::Symbol | Group::Mixed | Group::None, true) => self.put(&style.symhead_positive),
            (Group::Symbol | Group::Mixed | Group::None, false) => {
                self.put(&style.symhead_negative)
            }
            (Group::Number(_), true) => self.put(&style.numhead_positive),
            (Group::Number(_), false) => self.put(&style.numhead_negative),
            (Group::Letter, true) => self.put(&[letter.to_ascii_uppercase()]),
            (Group::Letter, false) => self.put(&[letter.to_ascii_lowercase()]),
        }
        self.put(&style.heading_suffix);
        true
    }

    fn start_run(&mut self, entry: &'a Entry) {
        self.run = Some(Run {
            first: entry,
            last: entry,
            encap: &entry.encap,
            is_explicit: entry.range == Range::Open,
        });
        if entry.range == Range::Open {
            self.open = Some(entry);
        }
    }

    /// The first page of an item.
    fn first(&mut self, entry: &'a Entry) {
        if entry.range == Range::Close {
            self.unmatched_close(entry);
        }
        self.start_run(entry);
    }

    fn unmatched_close(&mut self, entry: &Entry) {
        let operator = self.style.range_close;
        self.warn(
            entry,
            &[
                b"Unmatched range closing operator ",
                &[operator][..],
                b".\n",
            ]
            .concat(),
        );
    }

    /// One more page of an item.
    fn add(&mut self, previous: &Entry, entry: &'a Entry) {
        match self.open.is_some() {
            true => self.add_in_range(previous, entry),
            false => self.add_alone(entry),
        }
    }

    fn add_in_range(&mut self, previous: &Entry, entry: &'a Entry) {
        let Some(run) = &mut self.run else {
            return;
        };
        if entry.range == Range::Open {
            let operator = self.style.range_open;
            let text = [b"Extra range opening operator ", &[operator][..], b".\n"];
            self.warn(entry, &text.concat());
            return;
        }
        let is_other_kind = previous.page.kinds.first() != entry.page.kinds.first();
        if is_other_kind || run.last.page.distance_to(&entry.page).is_none() {
            let reason: &[u8] = match is_other_kind {
                true => b"are of different types",
                false => b"cross chap/sec breaks",
            };
            self.finish_run(Some(previous));
            let start = b"Illegal range formation: starting & ending pages ";
            self.warn(entry, &[&start[..], reason, b".\n"].concat());
            self.start_run(entry);
            if entry.range == Range::Close {
                self.open = None;
            }
            return;
        }
        run.last = entry;
        run.is_explicit = true;
        let is_other = !entry.encap.is_empty() && entry.encap != run.encap;
        if entry.range == Range::Close {
            self.open = None;
            if is_other {
                let start = b"Range closing operator has an inconsistent encapsulator ";
                self.warn(entry, &[&start[..], &entry.encap, b".\n"].concat());
            }
        } else if is_other {
            self.put_pages(
                &Run {
                    first: entry,
                    last: entry,
                    encap: &entry.encap,
                    is_explicit: false,
                },
                None,
            );
            let start = b"Inconsistent page encapsulator ";
            self.warn(
                entry,
                &[&start[..], &entry.encap, b" within range.\n"].concat(),
            );
        }
    }

    fn add_alone(&mut self, entry: &'a Entry) {
        let Some(run) = &mut self.run else {
            return self.first(entry);
        };
        let same_type = run.last.page.kinds.first() == entry.page.kinds.first();
        let distance = run.last.page.distance_to(&entry.page);
        let is_same_page = same_type && distance == Some(0);
        let is_same_encap = run.encap == entry.encap;
        let is_next = same_type && distance == Some(1) && !self.options.no_ranges;
        if is_same_encap && (is_same_page || is_next) {
            run.last = entry;
            if entry.range == Range::Open {
                self.open = Some(entry);
            }
        } else {
            self.finish_run(None);
            if is_same_page {
                self.warn(
                    entry,
                    b"Conflicting entries: multiple encaps for the same page under same key.\n",
                );
            }
            self.start_run(entry);
        }
        if entry.range == Range::Close {
            self.unmatched_close(entry);
        }
    }

    fn finish_run(&mut self, previous: Option<&Entry>) {
        if let Some(run) = self.run.take() {
            self.put_pages(&run, previous);
        }
    }

    fn finish_item(&mut self, previous: Option<&Entry>) {
        if let Some(entry) = self.open.take() {
            let text = [
                b"Unmatched range opening operator ",
                &[self.style.range_open][..],
                b".\n",
            ];
            self.warn(entry, &text.concat());
        }
        self.finish_run(previous);
        if self.has_pages {
            self.put_quietly(&self.style.delim_t);
            self.has_pages = false;
        }
    }

    fn put_pages(&mut self, run: &Run<'_>, previous: Option<&Entry>) {
        let style = self.style;
        let entry = run.first;
        let level = (0..LEVELS)
            .rev()
            .find(|&level| !entry.key[level].is_empty())
            .unwrap_or(0);
        let delimiter = match self.has_pages {
            true => &style.delim_n,
            false => &style.delim[level],
        };
        self.has_pages = true;
        self.put_quietly(delimiter);
        let (first, last) = (&run.first.page, &run.last.page);
        let mut text = first.text.clone();
        if first.parts != last.parts {
            // An extra range opener is ignored as a page. When another entry
            // ends the run, its predecessor still decides whether the run is
            // long enough for a range. At EOF use the last accepted page.
            let end = previous.map_or(last, |entry| &entry.page);
            let is_range = run.is_explicit
                || match first.distance_to(end) {
                    Some(1) => !style.suffix_2p.is_empty(),
                    Some(2..) => true,
                    _ => false,
                };
            // Suffixes always count the accepted pages.
            let suffix = match first.distance_to(last) {
                Some(1) => &style.suffix_2p,
                Some(2) if !style.suffix_3p.is_empty() => &style.suffix_3p,
                _ => &style.suffix_mp,
            };
            if !is_range || suffix.is_empty() {
                let delimiter = match is_range {
                    true => &style.delim_r,
                    false => &style.delim_n,
                };
                text.extend_from_slice(delimiter);
                text.extend_from_slice(&last.text);
            } else {
                text.extend_from_slice(suffix);
            }
        }
        if !run.encap.is_empty() {
            text = [
                &style.encap_prefix[..],
                run.encap,
                &style.encap_infix,
                &text,
                &style.encap_suffix,
            ]
            .concat();
        }
        if self.column + text.len() > style.line_max as usize {
            self.put(b"\n");
            self.column = style.indent_length as usize;
            self.put_quietly(&style.indent_space);
        }
        // Line ends inside delimiters, suffixes and encapsulators do
        // not contribute to the reported line number.
        self.put_quietly(&text);
    }
}

/// The number of levels at the start with the same texts.
fn same_levels(a: &Entry, b: &Entry) -> usize {
    (0..LEVELS)
        .position(|level| a.key[level] != b.key[level] || a.actual[level] != b.actual[level])
        .unwrap_or(LEVELS)
}
