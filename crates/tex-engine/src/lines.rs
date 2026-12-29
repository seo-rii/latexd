//! Line numbers that outlive the line: of groups, conditionals and lists that are open,
//! in the transcript, and in token lists.
//!
//! When an edit adds or removes lines, the rest of an earlier run is still good (see
//! [`crate::tail`]), but the later line numbers in it are not. So every stored number
//! knows its file, the engine notes where it has printed one, and the digits that
//! `\the\inputlineno` gives have an origin of their own. Any other use of a line number
//! by a macro is counted, because the rest of the run may depend on it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::constants::*;
use crate::state::*;

/// Origins from here on belong to the digits of line numbers.
const LINE_ORIGIN: u32 = 0b11 << 30;
const LINE_BITS: u32 = 17;
/// Files from here on have line numbers that count as used.
const MAX_FILE: u32 = 1 << (30 - LINE_BITS);

/// A line number, negative for some uses, with the file that it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Line {
    pub number: i32,
    /// One more than the index in `Engine::reads`. 0 stands for the terminal, for
    /// `\scantokens` and for files that the job itself has written.
    pub file: u32,
}

impl std::ops::Neg for Line {
    type Output = Self;

    fn neg(self) -> Self {
        Self {
            number: -self.number,
            ..self
        }
    }
}

impl Line {
    fn origin(self) -> Option<u32> {
        let number = u32::try_from(self.number).ok()?;
        let fits = self.file != 0 && self.file < MAX_FILE && number < 1 << LINE_BITS;
        fits.then_some(LINE_ORIGIN | self.file << LINE_BITS | number)
    }

    fn of_origin(origin: u32) -> Option<Self> {
        is_line_origin(origin).then_some(Self {
            number: (origin & ((1 << LINE_BITS) - 1)) as i32,
            file: (origin & !LINE_ORIGIN) >> LINE_BITS,
        })
    }

    fn digits(self) -> String {
        self.number.unsigned_abs().to_string()
    }

    /// The present number of the line.
    pub(crate) fn after(self, shifts: &[LineShift]) -> Self {
        let mut number = self.number.abs();
        for shift in shifts {
            if shift.file == self.file && number >= shift.from {
                number += shift.by;
            }
        }
        Self {
            number: number * self.number.signum(),
            ..self
        }
    }
}

/// How often the numbers of a file have been used.
pub(crate) fn uses_of_file(uses: &[u32], file: u32) -> u32 {
    uses.get(file as usize).copied().unwrap_or(0)
}

/// True for the origin of a digit of a line number.
#[inline(always)]
pub(crate) fn is_line_origin(origin: u32) -> bool {
    origin >= LINE_ORIGIN
}

/// The lines from `from` on have other numbers now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineShift {
    pub(crate) file: u32,
    from: i32,
    by: i32,
}

/// A line number in the transcript or on the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrintedLine {
    at: usize,
    line: Line,
    /// The layout of the message depends on the number of digits.
    rigid: bool,
}

/// The number that begins with the token `p`: its line and the token behind it.
/// `None` if some digits are missing.
pub(crate) fn number_in_list(token: impl Fn(Ptr) -> (Word, u32), p: Ptr) -> Option<(Line, Ptr)> {
    let origin = token(p).1;
    let line = Line::of_origin(origin)?;
    let mut p = p;
    for digit in line.digits().bytes() {
        if p == NULL || token(p).1 != origin || token(p).0.lh() != OTHER_TOKEN + i32::from(digit) {
            return None;
        }
        p = token(p).0.rh();
    }
    Some((line, p))
}

impl Engine {
    /// The file of an open input level, as in [`Line`].
    fn line_file(&self, level: usize) -> u32 {
        let file = self.input_file.get(level).and_then(Option::as_ref);
        let record = file.and_then(|file| file.record);
        record.map_or(0, |index| u32::try_from(index + 1).unwrap_or(u32::MAX))
    }

    /// The number of the current line, to be stored.
    #[inline]
    pub(crate) fn current_line(&mut self) -> Line {
        let line = Line {
            number: self.line,
            file: self.line_file(self.in_open as usize),
        };
        if line.file > u32::from(u16::MAX) {
            // It would not fit into a table entry.
            self.use_line_number(0);
            return Line { file: 0, ..line };
        }
        line
    }

    /// The current line of the file at an open input level.
    pub(crate) fn line_of_level(&self, level: usize) -> Line {
        Line {
            // It was saved when the next file was opened.
            number: match level == self.in_open as usize {
                true => self.line,
                false => self.line_stack[level + 1],
            },
            file: self.line_file(level),
        }
    }

    /// The result of `\the\inputlineno`: like `str_toks`, but the digits can be told
    /// from others.
    pub(crate) fn line_number_tokens(&mut self) -> Ptr {
        let line = self.current_line();
        let origin = match line.origin() {
            Some(origin) => origin,
            None => {
                if line.file != 0 {
                    self.use_line_number(line.file);
                }
                self.cur_org
            }
        };
        let mut p = TEMP_HEAD;
        self.set_link(p, NULL);
        for digit in line.digits().bytes() {
            p = self.store_token_after(p, OTHER_TOKEN + i32::from(digit), origin);
        }
        p
    }

    /// Remembers that a line number of a file decided something. 0 stands for any file.
    #[cold]
    pub(crate) fn use_line_number(&mut self, file: u32) {
        let file = file as usize;
        if self.line_uses.len() <= file {
            self.line_uses.resize(file + 1, 0);
        }
        self.line_uses[file] += 1;
    }

    /// The same for a digit with this origin.
    #[inline]
    pub(crate) fn use_line_digit(&mut self, origin: u32) {
        if let Some(line) = Line::of_origin(origin) {
            self.use_line_number(line.file);
        }
    }

    /// `get_next` has counted the present token, but it is only stored.
    #[inline]
    pub(crate) fn keep_line_digit(&mut self) {
        if let Some(line) = Line::of_origin(self.cur_org) {
            let uses = self.line_uses.get_mut(line.file as usize);
            if let Some(uses) = uses {
                *uses = uses.saturating_sub(1);
            }
        }
    }

    /// Prints a line number without its sign.
    pub(crate) fn print_line(&mut self, line: Line) {
        self.note_printed_line(line, false);
        self.print_int(line.number.abs());
    }

    /// The same where the number of digits determines the layout.
    pub(crate) fn print_line_in_context(&mut self, line: Line) {
        self.note_printed_line(line, true);
        self.print_int(line.number.abs());
    }

    fn note_printed_line(&mut self, line: Line, rigid: bool) {
        if line.file == 0 {
            return;
        }
        let place = |text: &[u8]| PrintedLine {
            at: text.len(),
            line: Line {
                number: line.number.abs(),
                ..line
            },
            rigid,
        };
        let (log, terminal) = match self.selector {
            NO_PRINT => return,
            TERM_ONLY => (false, true),
            LOG_ONLY => (true, false),
            TERM_AND_LOG => (true, true),
            _ => return self.use_line_number(line.file),
        };
        if log {
            self.log_lines.push(place(&self.log_file));
        }
        if terminal {
            self.term_lines.push(place(&self.term_out));
        }
    }

    /// Called before `show_token_list` prints the token `p`, a digit of a line number.
    /// Returns the number of digits that belong together.
    #[cold]
    pub(crate) fn note_line_number_in_list(&mut self, p: Ptr, whole_list: bool) -> usize {
        match number_in_list(|p| (self.mem.get(p), self.org.get(p)), p) {
            Some((line, _)) => {
                self.note_printed_line(line, !whole_list);
                line.digits().len()
            }
            None => {
                self.use_line_digit(self.origin(p));
                1
            }
        }
    }

    // --- after a run has been continued ------------------------------------------------

    /// Gives all stored line numbers their present values.
    pub(crate) fn settle_lines(&mut self) {
        if self.line_shifts.is_empty() {
            return;
        }
        let shifts = std::mem::take(&mut self.line_shifts);
        let after = |file: u32, number: i32| Line { number, file }.after(&shifts).number;
        self.line = after(self.line_file(self.in_open as usize), self.line);
        for level in 1..=self.in_open as usize {
            // The line of the file around this one.
            self.line_stack[level] = after(self.line_file(level - 1), self.line_stack[level]);
        }
        for list in self.nest.iter_mut().chain([&mut self.cur_list]) {
            list.mode_line = list.mode_line.after(&shifts);
        }
        self.if_line = self.if_line.after(&shifts);
        let mut p = self.cond_ptr;
        while p != NULL {
            self.set_condition_line(p, self.condition_line(p).after(&shifts));
            p = self.link(p);
        }
        for entry in &mut self.save_stack[..self.save_ptr as usize] {
            if entry.kind == LEVEL_BOUNDARY {
                entry.old.set_line(entry.old.line().after(&shifts));
            }
        }
        self.settle_line_numbers_in_lists(&shifts);
    }

    fn settle_line_numbers_in_lists(&mut self, shifts: &[LineShift]) {
        let origins = self.org.as_slice().iter().enumerate();
        let mut digits: BTreeSet<Ptr> = origins
            .filter(|(_, origin)| is_line_origin(**origin))
            .map(|(p, _)| p as Ptr)
            .collect();
        if digits.is_empty() {
            return;
        }
        let mut p = self.avail;
        while p != NULL {
            if digits.remove(&p) {
                self.set_origin(p, 0);
            }
            p = self.link(p);
        }
        let levels = self.input_stack.iter().chain([&self.cur_input]);
        let places: Vec<Ptr> = levels.map(|level| level.loc).collect();
        let inside: BTreeSet<Ptr> = digits
            .iter()
            .filter(|&&p| self.origin(self.link(p)) == self.origin(p))
            .map(|&p| self.link(p))
            .collect();
        for &first in digits.difference(&inside) {
            let mut p = first;
            let token = |engine: &Self, p: Ptr| (engine.mem.get(p), engine.org.get(p));
            while let Some((line, next)) = number_in_list(|p| token(self, p), p) {
                if places.iter().any(|place| inside.contains(place)) {
                    // Half of a number has been read.
                    return;
                }
                self.replace_line_number(p, line, line.after(shifts));
                p = next;
                if p == NULL {
                    break;
                }
            }
        }
    }

    /// `p` is the first digit.
    fn replace_line_number(&mut self, p: Ptr, old: Line, new: Line) {
        let Some(origin) = new.origin().filter(|_| new != old) else {
            return;
        };
        let (count, digits) = (old.digits().len(), new.digits());
        let mut last = p;
        for (index, digit) in digits.bytes().enumerate() {
            if index >= count {
                // After the digits that were there.
                let q = self.get_avail();
                self.set_link(q, self.link(last));
                self.set_link(last, q);
                last = q;
            } else if index > 0 {
                last = self.link(last);
            }
            self.set_info(last, OTHER_TOKEN + i32::from(digit));
            self.set_origin(last, origin);
        }
        for _ in digits.len()..count {
            let q = self.link(last);
            self.set_link(last, self.link(q));
            self.free_avail(q);
        }
    }
}

/// Pairs of lines that must be the same for two runs to go on in the same way.
#[derive(Default)]
pub(crate) struct LinePairs(BTreeSet<(u32, i32, i32)>);

impl LinePairs {
    /// `new` is a line of the present run and `old` one of the earlier run, for which
    /// `shifts` are still to be applied. False if they can't be the same.
    pub fn add(&mut self, new: Line, old: Line, shifts: &[LineShift]) -> bool {
        let old = old.after(shifts);
        if new.file != old.file || new.number.signum() != old.number.signum() {
            return false;
        }
        if new.file == 0 {
            return new == old;
        }
        self.0
            .insert((new.file, old.number.abs(), new.number.abs()));
        true
    }

    /// Finds out how the lines have moved. All later lines in a file that is still open
    /// move as far as its present line; `open` has these files.
    pub fn shifts(&self, open: &LinePairs) -> Result<Vec<LineShift>, &'static str> {
        const DIFFERENT: &str = "line";
        let mut moved: BTreeMap<u32, i32> = BTreeMap::new();
        for &(file, old, new) in &open.0 {
            let by = moved.entry(file).or_insert(new - old);
            if *by != new - old {
                return Err(DIFFERENT);
            }
        }
        for &(file, old, new) in &self.0 {
            let by = moved.entry(file).or_insert(0);
            if *by == 0 && !open.0.iter().any(|pair| pair.0 == file) {
                *by = new - old;
            }
        }
        let mut shifts = Vec::new();
        for (file, by) in moved {
            let pairs = open.0.iter().chain(&self.0).filter(|pair| pair.0 == file);
            let mut from = i32::MAX;
            let mut unmoved = 0;
            for &(_, old, new) in pairs {
                match new - old {
                    0 => unmoved = unmoved.max(old),
                    other if other == by => from = from.min(old),
                    _ => return Err(DIFFERENT),
                }
            }
            if by != 0 {
                if unmoved >= from {
                    return Err(DIFFERENT);
                }
                shifts.push(LineShift { file, from, by });
            }
        }
        Ok(shifts)
    }
}

/// The end of a printed text.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PrintedPlace {
    length: usize,
    /// `term_offset` or `file_offset`
    column: i32,
}

impl PrintedPlace {
    pub fn new(text: &[u8], column: i32) -> Self {
        Self {
            length: text.len(),
            column,
        }
    }
}

/// How the text that an earlier run printed after some place changes.
#[derive(Debug)]
pub(crate) struct NewText {
    /// The end of the text before that place, then and now.
    old: PrintedPlace,
    new: PrintedPlace,
    /// Position, old length and new text.
    numbers: Vec<(usize, usize, String)>,
    shifts: Vec<LineShift>,
}

impl NewText {
    /// `text` is what the earlier run had printed at its end, with the line numbers
    /// `printed`. `width` is the length at which lines are broken.
    pub fn new(
        old: PrintedPlace,
        new: PrintedPlace,
        (text, printed): (&[u8], &[PrintedLine]),
        shifts: &[LineShift],
        width: usize,
    ) -> Result<Self, &'static str> {
        const DIFFERENT: &str = "line number in a message";
        /// Messages are shorter.
        const RESERVE: usize = 10_000;
        let first_line = line_start(text, old.length);
        let moved = (new.column - old.column) as isize;
        if moved != 0 {
            let end = text[old.length..].iter().position(|&c| c == b'\n');
            let length = end.unwrap_or(text.len() - old.length);
            let longest = length + old.column.max(new.column) as usize;
            // Whether something fits in the line depends on its length.
            if old.column == 0 || new.column == 0 || longest + RESERVE > width {
                return Err("place in a printed line");
            }
        }
        let old_start = old.length;
        let mut numbers: Vec<(usize, usize, String)> = Vec::new();
        // The change of the length of each line of text.
        let mut lengths: HashMap<usize, isize> = HashMap::new();
        for printed in printed.iter().filter(|printed| printed.at >= old_start) {
            let new = printed.line.after(shifts);
            if new == printed.line {
                continue;
            }
            let (at, digits, new) = (printed.at, printed.line.digits(), new.digits());
            if text.get(at..at + digits.len()) != Some(digits.as_bytes()) {
                // It was cut off, or a line ended inside.
                return Err(DIFFERENT);
            }
            if digits.len() != new.len() {
                let start = line_start(text, at);
                let change =
                    lengths
                        .entry(start)
                        .or_insert(if start == first_line { moved } else { 0 });
                *change += new.len() as isize - digits.len() as isize;
                let end = text[at..].iter().position(|&c| c == b'\n');
                let length = end.map_or(text.len(), |end| at + end) - start;
                let new_length = length.saturating_add_signed(*change);
                // The next line may be the rest of this one.
                if printed.rigid || length.max(new_length) >= width {
                    return Err(DIFFERENT);
                }
            }
            numbers.push((at, digits.len(), new));
        }
        Ok(Self {
            old,
            new,
            numbers,
            shifts: shifts.to_vec(),
        })
    }

    /// Where a place in the text after the junction is now.
    pub fn place(&self, old: usize) -> usize {
        let numbers = self.numbers.iter().take_while(|number| number.0 < old);
        let grown: isize = numbers
            .map(|(_, length, new)| new.len() as isize - *length as isize)
            .sum();
        (old - self.old.length + self.new.length).saturating_add_signed(grown)
    }

    /// Changes `text` and its line numbers. The present run has printed `start`.
    /// Returns how much longer the last line is.
    pub fn apply(
        &self,
        text: &mut Vec<u8>,
        printed: &mut Vec<PrintedLine>,
        start: &[u8],
        start_lines: &[PrintedLine],
    ) -> i32 {
        let mut result = start.to_vec();
        let old_start = self.old.length;
        result.reserve(text.len().saturating_sub(old_start) + 100);
        let mut from = old_start;
        let last_line = line_start(text, text.len());
        let mut grown = 0;
        if last_line <= old_start {
            grown = self.new.column - self.old.column;
        }
        for (at, length, new) in &self.numbers {
            if at + length > text.len() {
                break;
            }
            result.extend_from_slice(&text[from..*at]);
            result.extend_from_slice(new.as_bytes());
            from = at + length;
            if *at >= last_line {
                grown += new.len() as i32 - *length as i32;
            }
        }
        result.extend_from_slice(text.get(from..).unwrap_or_default());
        *text = result;
        let later = printed
            .iter()
            .filter(|printed| printed.at >= old_start)
            .map(|printed| PrintedLine {
                at: self.place(printed.at),
                line: printed.line.after(&self.shifts),
                ..*printed
            });
        *printed = start_lines.iter().copied().chain(later).collect();
        grown
    }
}

fn line_start(text: &[u8], at: usize) -> usize {
    let before = text[..at].iter().rposition(|&c| c == b'\n');
    before.map_or(0, |end| end + 1)
}
