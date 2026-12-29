//! The typesetting side of e-TeX: mark classes, saved discards, and the other
//! extensions that change how lists of nodes are treated.
//!
//! Written from the e-TeX manual and from the observable behaviour of pdfTeX.

use crate::constants::*;
use crate::extcodes::*;
use crate::state::*;
use std::sync::Arc;

const TOP_MARK: usize = TOP_MARK_CODE as usize;
const FIRST_MARK: usize = FIRST_MARK_CODE as usize;
const BOT_MARK: usize = BOT_MARK_CODE as usize;
const SPLIT_FIRST_MARK: usize = SPLIT_FIRST_MARK_CODE as usize;
const SPLIT_BOT_MARK: usize = SPLIT_BOT_MARK_CODE as usize;

/// Indices of `disc_ptr`: the two lists, and the last node of the first one.
const PAGE_DISC: usize = 0;
const SPLIT_DISC: usize = 1;
const PAGE_DISC_TAIL: usize = 2;

// --- mark classes ------------------------------------------------------------

impl Engine {
    /// The mark that `\topmark` (index `kind`) and its relatives give for `class`.
    pub(crate) fn class_mark(&self, class: i32, kind: usize) -> Ptr {
        if class == 0 {
            self.cur_mark[kind]
        } else {
            self.class_marks.get(&class).map_or(NULL, |m| m[kind])
        }
    }

    /// Replaces one of the marks of a class, with the reference counts.
    fn set_class_mark(&mut self, class: i32, kind: usize, mark: Ptr) {
        let place = if class == 0 {
            &mut self.cur_mark[kind]
        } else {
            &mut self.class_marks.entry(class).or_insert([NULL; 5])[kind]
        };
        let old = std::mem::replace(place, mark);
        if mark != NULL {
            self.add_token_ref(mark);
        }
        if old != NULL {
            self.delete_token_ref(old);
        }
    }

    /// 386: reads the class number that `\topmarks` and its relatives need, and
    /// returns the mark that belongs to the current token.
    pub(crate) fn scan_current_mark(&mut self) -> R<Ptr> {
        let kind = self.cur_chr;
        if kind < MARKS_CODE {
            return Ok(self.class_mark(0, kind as usize));
        }
        self.scan_register_num()?;
        Ok(self.class_mark(self.cur_val, (kind - MARKS_CODE) as usize))
    }

    /// Class 0 and all classes that have had a mark on a page or in a split.
    fn known_mark_classes(&self) -> Vec<i32> {
        std::iter::once(0)
            .chain(self.class_marks.keys().copied())
            .collect()
    }

    /// 1012: the last mark of the previous page is the top mark of the new one.
    pub(crate) fn start_page_marks(&mut self) {
        for class in self.known_mark_classes() {
            let bot = self.class_mark(class, BOT_MARK);
            if bot != NULL {
                self.set_class_mark(class, TOP_MARK, bot);
                self.set_class_mark(class, FIRST_MARK, NULL);
            }
        }
    }

    /// 1016: the mark node `p` is on the page that is being completed.
    pub(crate) fn record_page_mark(&mut self, p: Ptr) {
        let (class, mark) = (self.mark_class(p), self.mark_ptr(p));
        if self.class_mark(class, FIRST_MARK) == NULL {
            self.set_class_mark(class, FIRST_MARK, mark);
        }
        self.set_class_mark(class, BOT_MARK, mark);
    }

    /// 1012: a page without marks has the top mark as its first mark.
    pub(crate) fn finish_page_marks(&mut self) {
        for class in self.known_mark_classes() {
            let top = self.class_mark(class, TOP_MARK);
            if top != NULL && self.class_mark(class, FIRST_MARK) == NULL {
                self.set_class_mark(class, FIRST_MARK, top);
            }
        }
    }

    /// 977: forgets the marks of the last `\vsplit`.
    pub(crate) fn clear_split_marks(&mut self) {
        for class in self.known_mark_classes() {
            if self.class_mark(class, SPLIT_FIRST_MARK) != NULL {
                self.set_class_mark(class, SPLIT_FIRST_MARK, NULL);
                self.set_class_mark(class, SPLIT_BOT_MARK, NULL);
            }
        }
    }

    /// 979: the mark node `p` is in the part that `\vsplit` takes.
    pub(crate) fn record_split_mark(&mut self, p: Ptr) {
        let (class, mark) = (self.mark_class(p), self.mark_ptr(p));
        if self.class_mark(class, SPLIT_FIRST_MARK) == NULL {
            self.set_class_mark(class, SPLIT_FIRST_MARK, mark);
        }
        self.set_class_mark(class, SPLIT_BOT_MARK, mark);
    }

    /// Drops all marks: a format does not contain them.
    pub(crate) fn forget_marks(&mut self) {
        for class in self.known_mark_classes() {
            for kind in 0..5 {
                self.set_class_mark(class, kind, NULL);
            }
        }
        self.class_marks.clear();
    }
}

// --- discarded items ---------------------------------------------------------

impl Engine {
    /// Appends the node `p`, which the page builder drops at the top of a page,
    /// to the list of `\pagediscards`.
    pub(crate) fn save_page_discard(&mut self, p: Ptr) {
        if self.disc_ptr[PAGE_DISC] == NULL {
            self.disc_ptr[PAGE_DISC] = p;
        } else {
            self.set_link(self.disc_ptr[PAGE_DISC_TAIL], p);
        }
        self.disc_ptr[PAGE_DISC_TAIL] = p;
    }

    pub(crate) fn flush_page_discards(&mut self) {
        let list = std::mem::take(&mut self.disc_ptr[PAGE_DISC]);
        self.flush_node_list(list);
    }

    pub(crate) fn flush_split_discards(&mut self) {
        let list = std::mem::take(&mut self.disc_ptr[SPLIT_DISC]);
        self.flush_node_list(list);
    }

    /// Makes `list` the material of `\splitdiscards`.
    pub(crate) fn save_split_discards(&mut self, list: Ptr) {
        self.disc_ptr[SPLIT_DISC] = list;
    }

    /// The list of `\pagediscards` or `\splitdiscards`, which is empty then.
    pub(crate) fn take_discards(&mut self, code: i32) -> Ptr {
        let which = if code == PAGE_DISCARDS_CODE {
            PAGE_DISC
        } else {
            SPLIT_DISC
        };
        std::mem::take(&mut self.disc_ptr[which])
    }
}

// --- penalty arrays ------------------------------------------------------------

impl Engine {
    /// Reads the new value of `\interlinepenalties` or one of its relatives. The
    /// `n` numbers are at `p + 1` to `p + n` of a node `p` with `info(p) = n`. The
    /// node has the size of a `\parshape` with `n` lines, so `eq_destroy` can free it.
    pub(crate) fn scan_penalties(&mut self) -> R<Ptr> {
        self.scan_optional_equals()?;
        self.scan_int()?;
        let n = self.cur_val;
        let mut p = NULL;
        if n > 0 {
            // `get_node` cannot report that there is no room for a very long array.
            if n >= (HI_BASE - self.lo_mem_max) / 2 {
                return self.overflow("main memory size", MEM_END_MAX);
            }
            p = self.get_node(2 * n + 1);
            self.set_info(p, n);
            for j in 1..=n {
                self.scan_int()?;
                self.set_mem_sc(p + j, self.cur_val);
            }
        }
        Ok(p)
    }

    /// The value with number `n` (from 1) of the penalty array `list`; the last
    /// value stands for all that follow. Nothing when the array is not set.
    fn nth_penalty(&self, list: Ptr, n: i32) -> Option<i32> {
        (list != NULL).then(|| self.mem_sc(list + n.min(self.info(list))))
    }

    /// 890: the penalty after line `cur_line` of a paragraph, which is not the last
    /// one of this part, without the `\brokenpenalty`.
    pub(crate) fn penalty_after_line(&self, cur_line: i32, before_display: bool) -> i32 {
        let between = self
            .nth_penalty(self.inter_line_penalties_ptr(), cur_line)
            .unwrap_or_else(|| self.inter_line_penalty());

        let from_start = cur_line.wrapping_sub(self.cur_list.prev_graf);
        let club = self
            .nth_penalty(self.club_penalties_ptr(), from_start)
            .unwrap_or_else(|| {
                if from_start == 1 {
                    self.club_penalty()
                } else {
                    0
                }
            });

        let to_end = self.par.best_line.wrapping_sub(cur_line).wrapping_sub(1);
        let (array, single) = if before_display {
            (
                self.display_widow_penalties_ptr(),
                self.display_widow_penalty(),
            )
        } else {
            (self.widow_penalties_ptr(), self.widow_penalty())
        };
        let widow = self
            .nth_penalty(array, to_end)
            .unwrap_or(if to_end == 1 { single } else { 0 });
        between.wrapping_add(club).wrapping_add(widow)
    }
}

// --- \lastlinefit ----------------------------------------------------------------

/// How the glue of a line has to change to give the line the desired width.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct LineFit {
    /// The desired width minus the natural width.
    shortfall: Scaled,
    /// The finite stretch or shrink of the line; for the last line of the paragraph
    /// the part of the shortfall that glue other than `\parfillskip` takes.
    glue: Scaled,
}

/// The state of `\lastlinefit` while a paragraph is broken into lines.
#[derive(Debug, Clone, Default)]
pub struct LastLineFit {
    /// The parameters of the paragraph allow a change of the last line.
    pub active: bool,
    /// The glue node with `\parfillskip`.
    pub fill_node: Ptr,
    /// The infinite stretch of `\parfillskip`, per order.
    fill: [Scaled; 3],
    /// The line that is under consideration.
    current: LineFit,
    /// The best line for each fitness class, like `best_place`.
    best: [LineFit; 4],
    /// The line in front of each breakpoint of this pass, by serial number.
    lines: Vec<LineFit>,
}

impl LastLineFit {
    /// A new pass begins with new serial numbers.
    pub(crate) fn start_pass(&mut self) {
        self.lines.clear();
    }

    /// The line under consideration is the best one of its class.
    #[inline]
    pub(crate) fn set_best(&mut self, fit_class: usize) {
        self.best[fit_class] = self.current;
    }

    /// The best line of a class ends at the breakpoint that is being recorded.
    #[inline]
    pub(crate) fn keep_line(&mut self, fit_class: usize) {
        if self.active {
            self.lines.push(self.best[fit_class]);
        }
    }
}

impl Engine {
    /// 827: finds out whether `\lastlinefit` has a meaning for this paragraph.
    pub(crate) fn start_last_line_fit(&mut self) {
        let spec = self.glue_ptr(self.par.fit.fill_node);
        let order = self.stretch_order(spec);
        let infinite = &self.par.background[3..6];
        self.par.fit.active = self.last_line_fit() > 0
            && self.stretch(spec) > 0
            && order > NORMAL
            && infinite.iter().all(|&stretch| stretch == 0);
        if self.par.fit.active {
            self.par.fit.fill = [0; 3];
            self.par.fit.fill[(order - FIL) as usize] = self.stretch(spec);
        }
    }

    /// The line in front of the breakpoint of the active node `r`.
    fn line_before(&self, r: Ptr) -> LineFit {
        match self.break_node(r) {
            NULL => LineFit::default(),
            passive => {
                let number = self.serial(passive) as usize;
                self.par
                    .fit
                    .lines
                    .get(number - 1)
                    .copied()
                    .unwrap_or_default()
            }
        }
    }

    /// 851: records the line from the active node `r` to the current breakpoint, with
    /// its totals `widths`. Returns its badness and fitness class, which are different
    /// from `b` and `fit_class` when it is a last line whose glue changes.
    pub(crate) fn fit_line(
        &mut self,
        r: Ptr,
        shortfall: Scaled,
        widths: &[Scaled; 7],
        b: i32,
        fit_class: i32,
    ) -> (i32, i32) {
        let infinite = shortfall > 0 && widths[3..6].iter().any(|&stretch| stretch != 0);
        self.par.fit.current = if infinite || self.par.cur_p == NULL {
            LineFit::default()
        } else {
            let glue = match shortfall {
                1.. => widths[2],
                0 => 0,
                _ => widths[6],
            };
            LineFit { shortfall, glue }
        };
        if infinite && self.par.cur_p == NULL {
            return self
                .fit_last_line(r, shortfall, widths)
                .unwrap_or((b, fit_class));
        }
        (b, fit_class)
    }

    /// Changes the last line like the line in front of it, if the conditions of the
    /// manual hold. Returns the new badness and fitness class.
    fn fit_last_line(
        &mut self,
        r: Ptr,
        shortfall: Scaled,
        widths: &[Scaled; 7],
    ) -> Option<(i32, i32)> {
        let previous = self.line_before(r);
        if previous.shortfall == 0 || previous.glue <= 0 || widths[3..6] != self.par.fit.fill {
            return None;
        }
        let stretching = previous.shortfall > 0;
        let glue = if stretching { widths[2] } else { widths[6] };
        if glue <= 0 {
            return None;
        }
        let mut change = fraction_of(glue, previous.shortfall, previous.glue);
        if self.last_line_fit() < 1000 {
            change = fraction_of(change, self.last_line_fit(), 1000);
        }
        let result = match change {
            0 => return None,
            1.. => {
                change = change.min(shortfall);
                let b = self.badness(change, glue);
                let fit_class = match b {
                    100.. => VERY_LOOSE_FIT,
                    13..=99 => LOOSE_FIT,
                    _ => DECENT_FIT,
                };
                (b, fit_class)
            }
            _ => {
                change = change.max(-glue);
                let b = self.badness(-change, glue);
                (b, if b > 12 { TIGHT_FIT } else { DECENT_FIT })
            }
        };
        self.par.fit.current = LineFit {
            shortfall,
            glue: change,
        };
        Some(result)
    }

    /// 846: the additional tracing output for the last recorded breakpoint.
    pub(crate) fn print_line_fit(&mut self) {
        if self.par.fit.active
            && let Some(&line) = self.par.fit.lines.last()
        {
            self.print_s(" s=");
            self.print_scaled(line.shortfall);
            self.print_s(if self.par.cur_p == NULL { " a=" } else { " g=" });
            self.print_scaled(line.glue);
        }
    }

    /// 863: `\parfillskip` takes what is left of the shortfall in the chosen last line.
    pub(crate) fn adjust_last_line(&mut self) {
        if !self.par.fit.active {
            return;
        }
        let line = self.line_before(self.par.best_bet);
        if line.shortfall == 0 {
            return;
        }
        let node = self.par.fit.fill_node;
        let old = self.glue_ptr(node);
        let new = self.new_spec(old);
        self.set_width(new, self.width(old) + line.shortfall - line.glue);
        self.set_stretch(new, 0);
        self.delete_glue_ref(old);
        self.set_glue_ptr(node, new);
    }
}

// --- \savinghyphcodes -----------------------------------------------------------

impl Engine {
    /// The end of `\patterns`: with a positive `\savinghyphcodes`, words of this
    /// language are hyphenated with the present `\lccode` values from now on.
    pub(crate) fn save_hyph_codes(&mut self) {
        if self.saving_hyph_codes() > 0 {
            let mut codes: Vec<_> = (0..256).map(|c| self.pattern_letter(c)).collect();
            if self.unicode {
                let base = crate::charcodes::code_place(LC_CODE_BASE, 256) - 256;
                for (first, length, delta) in self.char_codes.runs() {
                    let c = first - base;
                    if (256..=MAX_CHAR).contains(&c) {
                        codes.extend([c, c + length, delta]);
                    }
                }
            }
            Arc::make_mut(&mut self.hyph)
                .hyph_codes
                .insert(self.cur_lang, codes);
        }
    }

    /// The lowercase code of the character `c` for hyphenation in the current
    /// language. Saved codes are valid when the patterns have been compressed.
    #[inline]
    pub(crate) fn hyph_code(&self, c: i32) -> i32 {
        if !self.hyph.trie_not_ready
            && let Some(codes) = self.hyph.hyph_codes.get(&self.cur_lang)
        {
            if c < 256 {
                return codes.get(c as usize).copied().unwrap_or(0);
            }
            let (runs, _) = codes[256..].as_chunks::<3>();
            let i = runs.partition_point(|&[_, end, _]| end <= c);
            return match runs.get(i) {
                Some(&[start, _, delta]) if start <= c => c + delta,
                _ => 0,
            };
        }
        self.pattern_letter(c)
    }

    /// Patterns and exception keys use the uncompressed lowercase codes.
    pub(crate) fn pattern_letter(&self, c: i32) -> i32 {
        self.lc_code(c)
    }
}

/// `x * n / d` for positive `d`, rounded to the nearest integer and kept in the
/// range of dimensions.
fn fraction_of(x: Scaled, n: i32, d: i32) -> Scaled {
    let (product, d) = (i64::from(x) * i64::from(n), i64::from(d));
    let rounded = (2 * product.abs() + d) / (2 * d);
    let limited = rounded.min(i64::from(MAX_DIMEN)) as i32;
    if product < 0 { -limited } else { limited }
}
