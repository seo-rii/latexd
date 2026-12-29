//! Taking over the end of an earlier run.
//!
//! After an edit, a run often comes back to a state from which everything goes on
//! as before: usually at the first page break that is where it was. Then the later
//! pages of the earlier run are also those of this one.
//!
//! [`compare`] decides whether two states have the same future. They need not be
//! equal: the engine may have allocated nodes, strings and control sequences in
//! another order, and what it has already written may differ. [`Junction::carry_over`]
//! then turns a later state of the earlier run into the one that the new run would
//! reach. If the job reads a file whose contents differ, the futures are the same until
//! then.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::cond::line_in_condition;
use crate::constants::*;
use crate::host::{InFile, OutFile, ReadRecord, plain_name};
use crate::lines::{
    Line, LinePairs, LineShift, NewText, PrintedPlace, is_line_origin, number_in_list, uses_of_file,
};
use crate::pdf::page::{Page, PageOp};
use crate::pdfext::{PDF_NODE_SIZE, is_pdf_node};
use crate::pdfstate::{Object, OpenLink, PdfState, Spec};
use crate::snapshot::Snapshot;
use crate::state::*;
use crate::tailfont::FontPairs;

/// `Err` names what is different.
type Same = Result<(), &'static str>;

fn check(same: bool, what: &'static str) -> Same {
    if same { Ok(()) } else { Err(what) }
}

/// Compares fields of two structures by name.
macro_rules! same_fields {
    ($a:expr, $b:expr, $($field:ident),+ $(,)?) => {
        $(check($a.$field == $b.$field, stringify!($field))?;)+
    };
}

fn same_arc<T: PartialEq + ?Sized>(a: &Arc<T>, b: &Arc<T>) -> bool {
    Arc::ptr_eq(a, b) || **a == **b
}

/// The two states and how the names of one correspond to those of the other.
struct Pair<'a> {
    a: &'a Snapshot,
    b: &'a Snapshot,
    /// The files as the earlier run read them. A snapshot may be older than the run it
    /// belongs to, and then it has older contents.
    files: &'a [ReadRecord],
    /// String numbers below this one mean the same in both.
    strings: i32,
    /// Control sequences below this position have the same names in both.
    names: Ptr,
    /// Positions in `a` of the other control sequences, by name, and the same for `b`.
    by_name: [HashMap<Vec<u8>, Ptr>; 2],
    fonts: FontPairs,
    lines: RefCell<LinePairs>,
}

/// Where a node or token list of `a` is in `b`.
type Places = HashMap<Ptr, Ptr>;

impl<'a> Pair<'a> {
    fn new(a: &'a Snapshot, b: &'a Snapshot, files: &'a [ReadRecord]) -> Self {
        let last = a.rest.str_ptr.min(b.rest.str_ptr);
        let starts = a.str_start.first_difference(&b.str_start, last + 1);
        let characters = a.str_start.get((starts - 1).max(0));
        let same = a.str_pool.first_difference(&b.str_pool, characters);
        // The last string that ends before the first difference.
        let (mut low, mut high) = (0, (starts - 1).max(0));
        while low < high {
            let middle = (low + high + 1) / 2;
            if a.str_start.get(middle) <= same {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        let mut pair = Self {
            a,
            b,
            files,
            strings: low,
            names: HASH_BASE,
            by_name: Default::default(),
            fonts: FontPairs::default(),
            lines: RefCell::default(),
        };
        let used = a.rest.hash_used.min(b.rest.hash_used);
        pair.names = (HASH_BASE..used)
            .find(|&p| !pair.same_string(a.hash.get(p).text, b.hash.get(p).text))
            .unwrap_or(used);
        for (index, snapshot) in [a, b].into_iter().enumerate() {
            for p in pair.names..snapshot.rest.hash_used {
                let text = snapshot.hash.get(p).text;
                if text != 0 {
                    pair.by_name[index].insert(snapshot.string(text).collect(), p);
                }
            }
        }
        pair
    }

    fn same_string(&self, s: i32, t: i32) -> bool {
        (s == t && s < self.strings) || self.a.string(s).eq(self.b.string(t))
    }

    fn is_moving_name(p: Ptr) -> bool {
        (HASH_BASE..FROZEN_CONTROL_SEQUENCE).contains(&p)
    }

    /// True if the control sequence `p` of `a` has the name of `q` in `b`.
    fn same_name(&self, p: Ptr, q: Ptr) -> bool {
        let fonts = FONT_ID_BASE..UNDEFINED_CONTROL_SEQUENCE;
        if fonts.contains(&p) && fonts.contains(&q) {
            return self.fonts.number(p - FONT_ID_BASE) == q - FONT_ID_BASE;
        }
        if p == q && (!Self::is_moving_name(p) || p < self.names) {
            return true;
        }
        Self::is_moving_name(p)
            && Self::is_moving_name(q)
            && self.same_string(self.a.hash.get(p).text, self.b.hash.get(q).text)
    }

    fn same_token(&self, t: i32, u: i32) -> bool {
        if t >= CS_TOKEN_FLAG && u >= CS_TOKEN_FLAG {
            self.same_name(t - CS_TOKEN_FLAG, u - CS_TOKEN_FLAG)
        } else {
            t == u
        }
    }

    /// False if the lines are different ones. Otherwise the lists of all pairs shows
    /// later whether they can be the same.
    fn same_line(&self, x: Line, y: Line) -> bool {
        let shifts = &self.b.rest.line_shifts;
        self.lines.borrow_mut().add(x, y, shifts)
    }

    /// How the numbers of the lines have changed.
    fn line_shifts(&self) -> Result<Vec<LineShift>, &'static str> {
        let (a, b) = (&*self.a.rest, &*self.b.rest);
        let mut open = LinePairs::default();
        for level in 0..=a.in_open as usize {
            let (x, y) = (a.line_of_level(level), b.line_of_level(level));
            check(open.add(x, y, &b.line_shifts), "line")?;
        }
        self.lines.borrow().shifts(&open)
    }

    // --- token lists and small records -----------------------------------------------

    /// Compares token lists from the first token on.
    fn tokens(&self, mut p: Ptr, mut q: Ptr, places: &mut Option<&mut Places>) -> bool {
        while p != NULL && q != NULL {
            if let Some(places) = places {
                places.insert(p, q);
            }
            if is_line_origin(self.a.org.get(p)) && is_line_origin(self.b.org.get(q)) {
                let number = |state: &Snapshot, p: Ptr| {
                    number_in_list(|p| (state.mem.get(p), state.org.get(p)), p)
                };
                match (number(self.a, p), number(self.b, q)) {
                    (Some((x, next)), Some((y, other))) if self.same_line(x, y) => {
                        (p, q) = (next, other);
                        continue;
                    }
                    _ => return false,
                }
            }
            let (x, y) = (self.a.mem.get(p), self.b.mem.get(q));
            if !self.same_token(x.lh(), y.lh()) {
                return false;
            }
            (p, q) = (x.rh(), y.rh());
        }
        p == q
    }

    /// Compares token lists that start with a reference count.
    fn counted_tokens(&self, p: Ptr, q: Ptr) -> bool {
        if p == NULL || q == NULL {
            return p == q;
        }
        self.tokens(self.a.mem.get(p).rh(), self.b.mem.get(q).rh(), &mut None)
    }

    fn glue(&self, p: Ptr, q: Ptr) -> bool {
        if p == q && p <= LO_MEM_STAT_MAX {
            return true;
        }
        if p == NULL || q == NULL {
            return false;
        }
        let (a, b) = (&self.a.mem, &self.b.mem);
        // The high half of the first word is a reference count.
        a.get(p).lh() == b.get(q).lh() && (1..4).all(|k| a.get(p + k).int() == b.get(q + k).int())
    }

    fn shape(&self, p: Ptr, q: Ptr) -> bool {
        if p == NULL || q == NULL {
            return p == q;
        }
        let (a, b) = (&self.a.mem, &self.b.mem);
        let n = a.get(p).lh();
        n == b.get(q).lh() && (1..=2 * n).all(|k| a.get(p + k).int() == b.get(q + k).int())
    }

    /// Compares two values of the table of equivalents.
    fn meaning(&self, x: EqEntry, y: EqEntry) -> bool {
        if (x.kind, x.level) != (y.kind, y.level) {
            return false;
        }
        match i32::from(x.kind) {
            CALL | LONG_CALL | OUTER_CALL | LONG_OUTER_CALL => {
                self.counted_tokens(x.equiv, y.equiv)
            }
            GLUE_REF => self.glue(x.equiv, y.equiv),
            SHAPE_REF => self.shape(x.equiv, y.equiv),
            BOX_REF => self.nodes(x.equiv, y.equiv, &mut Places::new()),
            SET_FONT => self.fonts.number(x.equiv) == y.equiv,
            _ => x.equiv == y.equiv,
        }
    }

    /// Compares two values of the entry `p`.
    fn value(&self, p: Ptr, x: EqEntry, y: EqEntry) -> bool {
        if (CUR_FONT_LOC..CAT_CODE_BASE).contains(&p) || p >= crate::charcodes::FAMILY_BASE {
            let font = self.fonts.number(x.equiv);
            return (x.kind, x.level, font) == (y.kind, y.level, y.equiv);
        }
        self.meaning(x, y)
    }

    // --- nodes -----------------------------------------------------------------------

    /// Compares two node lists and records which node corresponds to which.
    fn nodes(&self, p: Ptr, q: Ptr, places: &mut Places) -> bool {
        let mut lists = vec![(p, q)];
        while let Some((mut p, mut q)) = lists.pop() {
            while p != NULL && q != NULL {
                if !self.node(p, q, &mut lists) {
                    return false;
                }
                places.insert(p, q);
                p = self.a.mem.get(p).rh();
                q = self.b.mem.get(q).rh();
            }
            if p != q {
                return false;
            }
        }
        true
    }

    /// Compares two nodes without their links; their sublists are added to `lists`.
    fn node(&self, p: Ptr, q: Ptr, lists: &mut Vec<(Ptr, Ptr)>) -> bool {
        let (a, b) = (&self.a.mem, &self.b.mem);
        let head = a.get(p);
        let character = |x: Word, y: Word| self.fonts.number(x.b0()) == y.b0() && x.b1() == y.b1();
        if p >= HI_BASE || q >= HI_BASE {
            return p >= HI_BASE && q >= HI_BASE && character(head, b.get(q));
        }
        // Type and subtype.
        if head.lh() != b.get(q).lh() {
            return false;
        }
        let same_ints = |words: std::ops::Range<i32>| {
            words
                .into_iter()
                .all(|k| a.get(p + k).int() == b.get(q + k).int())
        };
        let (x, y) = (a.get(p + 1), b.get(q + 1));
        match head.b0() {
            HLIST_NODE | VLIST_NODE => {
                let list = (a.get(p + LIST_OFFSET), b.get(q + LIST_OFFSET));
                lists.push((list.0.rh(), list.1.rh()));
                same_ints(1..LIST_OFFSET)
                    && list.0.lh() == list.1.lh()
                    && a.get(p + GLUE_OFFSET) == b.get(q + GLUE_OFFSET)
            }
            RULE_NODE => same_ints(1..RULE_NODE_SIZE),
            INS_NODE => {
                let (list, other) = (a.get(p + 4), b.get(q + 4));
                lists.push((list.lh(), other.lh()));
                same_ints(1..4) && self.glue(list.rh(), other.rh())
            }
            WHATSIT_NODE => match head.b1() {
                OPEN_NODE => {
                    let (z, w) = (a.get(p + 2), b.get(q + 2));
                    x.lh() == y.lh()
                        && self.same_string(x.rh(), y.rh())
                        && self.same_string(z.lh(), w.lh())
                        && self.same_string(z.rh(), w.rh())
                }
                WRITE_NODE | SPECIAL_NODE => {
                    x.lh() == y.lh() && self.counted_tokens(x.rh(), y.rh())
                }
                CLOSE_NODE => x.lh() == y.lh(),
                LANGUAGE_NODE => x == y,
                subtype if is_pdf_node(subtype) => {
                    let index = |word: Word| word.lh() as usize;
                    let (first, second) = (
                        self.a.rest.pdf.specs.get(index(a.get(p + 4))),
                        self.b.rest.pdf.specs.get(index(b.get(q + 4))),
                    );
                    const { assert!(PDF_NODE_SIZE == 5) };
                    same_ints(1..4) && self.optional_spec(first, second)
                }
                _ => false,
            },
            GLUE_NODE => {
                lists.push((x.rh(), y.rh()));
                self.glue(x.lh(), y.lh())
            }
            KERN_NODE | MATH_NODE | PENALTY_NODE => x.int() == y.int(),
            LIGATURE_NODE => {
                lists.push((x.rh(), y.rh()));
                character(x, y)
            }
            DISC_NODE => {
                lists.push((x.lh(), y.lh()));
                lists.push((x.rh(), y.rh()));
                true
            }
            ADJUST_NODE => {
                lists.push((x.lh(), y.lh()));
                true
            }
            MARK_NODE => x.rh() == y.rh() && self.counted_tokens(x.lh(), y.lh()),
            // Alignments and formulas are not cut at a page break.
            _ => false,
        }
    }

    fn optional_spec(&self, x: Option<&Spec>, y: Option<&Spec>) -> bool {
        match (x, y) {
            (
                Some(Spec::LateLiteral { mode, tokens }),
                Some(Spec::LateLiteral {
                    mode: other,
                    tokens: list,
                }),
            ) => mode == other && self.counted_tokens(*tokens, *list),
            _ => x == y,
        }
    }

    // --- the table of equivalents -----------------------------------------------------

    fn equivalents(&self) -> Same {
        let (a, b) = (&self.a.eqtb, &self.b.eqtb);
        let undefined = |entry: EqEntry| i32::from(entry.kind) == UNDEFINED_CS;
        for page in 0..a.page_count().max(b.page_count()) {
            let start = (page * crate::paged::PAGE_LEN) as i32;
            let end = start + crate::paged::PAGE_LEN as i32;
            // Boxes can change without a change of the table.
            let boxes = start.max(BOX_BASE)..end.min(BOX_BASE + MAX_REGISTERS);
            for p in boxes.clone() {
                check(self.meaning(a.get(p), b.get(p)), "box")?;
            }
            if a.shares_page(b, page) {
                continue;
            }
            for p in start..end {
                let moved = Self::is_moving_name(p) && p >= self.names;
                // Those of the fonts have been compared with them.
                let font = (FONT_ID_BASE..UNDEFINED_CONTROL_SEQUENCE).contains(&p);
                if moved || font || boxes.contains(&p) {
                    continue;
                }
                let what = match p {
                    ..HASH_BASE => "meaning of a character",
                    HASH_BASE..GLUE_BASE => "meaning of a control sequence",
                    GLUE_BASE..LOCAL_BASE => "glue parameter",
                    LOCAL_BASE..BOX_BASE => "token parameter",
                    BOX_BASE..INT_BASE => "code or font",
                    _ => "number",
                };
                check(self.value(p, a.get(p), b.get(p)), what)?;
            }
        }
        // Codes are numbers.
        let mut codes = self.a.rest.char_codes.differences(&self.b.rest.char_codes);
        check(codes.next().is_none(), "code of a character")?;
        #[cfg(feature = "luatex")]
        check(
            self.a.rest.char_codes.cat_tables == self.b.rest.char_codes.cat_tables,
            "category code tables",
        )?;
        #[cfg(feature = "luatex")]
        check(
            self.a.rest.char_codes.attributes == self.b.rest.char_codes.attributes,
            "attribute registers",
        )?;
        // Equal addresses in separate snapshots can hold different tokens.
        let left = &self.a.rest.char_codes.sparse;
        let right = &self.b.rest.char_codes.sparse;
        check(
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right.iter())
                    .all(|(&(p, x), &(q, y))| p == q && self.value(p, x, y)),
            "inter-character tokens or math families",
        )?;
        // Names that only one state has seen must have no meaning.
        for (name, &p) in &self.by_name[0] {
            let same = match self.by_name[1].get(name) {
                Some(&q) => self.meaning(a.get(p), b.get(q)),
                None => undefined(a.get(p)),
            };
            check(same, "meaning of a new control sequence")?;
        }
        for (name, &q) in &self.by_name[1] {
            let known = self.by_name[0].contains_key(name);
            check(known || undefined(b.get(q)), "missing control sequence")?;
        }
        for p in FROZEN_CONTROL_SEQUENCE..FONT_ID_BASE {
            let (text, other) = (self.a.hash.get(p).text, self.b.hash.get(p).text);
            check(self.same_string(text, other), "name of a control sequence")?;
        }
        // Statistics of the memory would show the differences.
        let tracing = a.get(INT_BASE + TRACING_STATS_CODE).equiv;
        check(tracing <= 1, "\\tracingstats")
    }

    fn save_stack(&self) -> Same {
        let used = |engine: &'a Engine| engine.save_stack.iter().take(engine.save_ptr as usize);
        let (a, b) = (used(&self.a.rest), used(&self.b.rest));
        for (x, y) in a.zip(b) {
            let same = (x.kind, x.level) == (y.kind, y.level)
                && match x.kind {
                    INSERT_TOKEN => self.same_token(x.index, y.index),
                    RESTORE_OLD_VALUE => {
                        self.same_name(x.index, y.index) && self.value(x.index, x.old, y.old)
                    }
                    RESTORE_ZERO => self.same_name(x.index, y.index),
                    LEVEL_BOUNDARY => {
                        (x.index, x.old.level) == (y.index, y.old.level)
                            && self.same_line(x.old.line(), y.old.line())
                    }
                    _ => x.index == y.index && x.old == y.old,
                };
            check(same, "save stack")?;
        }
        Ok(())
    }

    // --- input ------------------------------------------------------------------------

    fn input_level(&self, x: &InState, y: &InState) -> bool {
        if (x.state, x.index) != (y.state, y.index) {
            return false;
        }
        if x.state != TOKEN_LIST {
            // Positions in `buffer`, and the name of the file.
            return (x.start, x.loc, x.limit) == (y.start, y.loc, y.limit)
                && match x.name.min(y.name) {
                    // The terminal, a `\read` or `\scantokens`.
                    ..256 => x.name == y.name,
                    _ => self.same_string(x.name, y.name),
                };
        }
        if matches!(x.index, U_TEMPLATE | V_TEMPLATE) {
            return false;
        }
        if x.index == MACRO && (x.limit != y.limit || !self.same_name(x.name, y.name)) {
            return false;
        }
        let mut places = Places::new();
        let (mut p, mut q) = (x.start, y.start);
        if x.index >= MACRO {
            // The reference count does not matter.
            (p, q) = (self.a.mem.get(p).rh(), self.b.mem.get(q).rh());
        }
        self.tokens(p, q, &mut Some(&mut places))
            && (x.loc == NULL && y.loc == NULL || places.get(&x.loc) == Some(&y.loc))
    }

    fn input_files(&self, a: &[Option<InFile>], b: &[Option<InFile>]) -> Same {
        // Files above the innermost open level are closed.
        for index in 0..a.len().max(b.len()) {
            let same = match (a.get(index).and_then(Option::as_ref), b.get(index)) {
                (None, None | Some(None)) => true,
                (Some(x), Some(Some(y))) => {
                    let scanned = match (&x.scanned, &y.scanned) {
                        (None, None) => true,
                        (Some(x), Some(y)) => {
                            (&x.newline, x.line_start, x.traced)
                                == (&y.newline, y.line_start, y.traced)
                        }
                        _ => false,
                    };
                    let file = y.record.and_then(|index| self.files.get(index));
                    let data = file.and_then(|file| file.data.as_ref()).unwrap_or(&y.data);
                    scanned
                        && x.path == y.path
                        && (x.record, x.eof_seen, x.encoding) == (y.record, y.eof_seen, y.encoding)
                        && x.data.get(x.pos..) == data.get(y.pos..)
                }
                _ => false,
            };
            check(same, "input file")?;
        }
        Ok(())
    }

    // --- lists under construction -------------------------------------------------------

    fn list_state(&self, x: &ListState, y: &ListState, places: &mut Places) -> bool {
        let ListState {
            mode,
            head,
            tail,
            prev_graf,
            mode_line,
            prev_depth,
            space_factor,
            clang,
            incompleat_noad,
            delim_ptr,
            open_segments,
            display_frame,
        } = *x;
        places.insert(head, y.head);
        mode.abs() != MMODE
            && (mode, prev_graf) == (y.mode, y.prev_graf)
            && self.same_line(mode_line, y.mode_line)
            && (prev_depth, space_factor, clang) == (y.prev_depth, y.space_factor, y.clang)
            && [incompleat_noad, delim_ptr, open_segments, display_frame] == [NULL; 4]
            && [
                y.incompleat_noad,
                y.delim_ptr,
                y.open_segments,
                y.display_frame,
            ] == [NULL; 4]
            && self.nodes(
                self.a.mem.get(head).rh(),
                self.b.mem.get(y.head).rh(),
                places,
            )
            && places.get(&tail) == Some(&y.tail)
    }

    fn lists(&self) -> Same {
        let (a, b) = (&*self.a.rest, &*self.b.rest);
        let mut places = Places::from([
            (NULL, NULL),
            (PAGE_HEAD, PAGE_HEAD),
            (CONTRIB_HEAD, CONTRIB_HEAD),
        ]);
        check(a.nest.len() == b.nest.len(), "nest")?;
        let levels = a.nest.iter().zip(&b.nest);
        for (x, y) in levels.chain([(&a.cur_list, &b.cur_list)]) {
            check(self.list_state(x, y, &mut places), "current list")?;
        }
        let first = |snapshot: &Snapshot, head: Ptr| snapshot.mem.get(head).rh();
        let (p, q) = (first(self.a, PAGE_HEAD), first(self.b, PAGE_HEAD));
        check(self.nodes(p, q, &mut places), "page")?;
        for snapshot in [self.a, self.b] {
            let insertions = first(snapshot, PAGE_INS_HEAD) != PAGE_INS_HEAD;
            check(!insertions, "insertions on the page")?;
        }
        for (&p, &q) in a.disc_ptr.iter().zip(&b.disc_ptr).take(2) {
            check(self.nodes(p, q, &mut places), "discarded items")?;
        }
        let interior = [
            (a.page_tail, b.page_tail),
            (a.best_page_break, b.best_page_break),
            (a.disc_ptr[2], b.disc_ptr[2]),
        ];
        for (p, q) in interior {
            check(places.get(&p) == Some(&q), "place in the page")?;
        }
        let glue = a.last_glue == b.last_glue && a.last_glue == MAX_HALFWORD
            || a.last_glue != MAX_HALFWORD
                && b.last_glue != MAX_HALFWORD
                && self.glue(a.last_glue, b.last_glue);
        check(glue, "last glue")?;

        // Conditions, and what was open when each file started.
        let mut conditions = Places::from([(NULL, NULL)]);
        let (mut p, mut q) = (a.cond_ptr, b.cond_ptr);
        while p != NULL && q != NULL {
            conditions.insert(p, q);
            let (x, y) = (self.a.mem.get(p), self.b.mem.get(q));
            let line = |state: &Snapshot, p: Ptr| line_in_condition(state.mem.get(p + 1));
            let same = x.lh() == y.lh() && self.same_line(line(self.a, p), line(self.b, q));
            check(same, "condition")?;
            (p, q) = (x.rh(), y.rh());
        }
        check(p == q, "conditions")?;
        // Entries above the innermost open file are left from earlier ones.
        let open = a.in_open as usize + 1;
        for (x, y) in a.level_start.iter().zip(&b.level_start).take(open) {
            let same = x.level == y.level && conditions.get(&x.condition) == Some(&y.condition);
            check(same, "start of an input level")?;
        }
        Ok(())
    }

    fn marks(&self) -> Same {
        let (a, b) = (&*self.a.rest, &*self.b.rest);
        let same =
            |x: &[Ptr; 5], y: &[Ptr; 5]| x.iter().zip(y).all(|(&p, &q)| self.counted_tokens(p, q));
        check(same(&a.cur_mark, &b.cur_mark), "marks")?;
        let classes = a.class_marks.len() == b.class_marks.len()
            && a.class_marks
                .iter()
                .zip(&b.class_marks)
                .all(|((class, x), (other, y))| class == other && same(x, y));
        check(classes, "marks")
    }

    // --- PDF ----------------------------------------------------------------------------

    fn pdf(&self, last: &Snapshot) -> Same {
        let (a, b) = (&self.a.rest.pdf, &self.b.rest.pdf);
        let PdfState {
            // Whatsit nodes look into it.
            specs: _,
            objects,
            pages,
            page_objects: _,
            dests,
            referenced,
            written,
            color_stacks: _,
            outlines,
            form_count: _,
            image_count: _,
            images,
            last_obj: _,
            last_xform: _,
            last_ximage: _,
            last_ximage_pages: _,
            last_ximage_colordepth: _,
            last_annot: _,
            last_link,
            numbers_links,
            last_x_pos: _,
            last_y_pos: _,
            snap_ref_v: _,
            retval: _,
            fixed_output,
            file_setup: _,
            // The last page is finished.
            page: _,
            shipping,
            place: _,
            matrix: _,
            saved_matrices: _,
            waiting_forms: _,
            open_links,
            // An article can only run while its page is being shipped.
            thread: _,
            running_links: _,
            info: _,
            catalog: _,
            open_action: _,
            names: _,
            trailer: _,
            trailer_id: _,
            map_changes: _,
            job_map: _,
            glyph_to_unicode,
            font_objects: _,
            font_attrs: _,
            included_chars: _,
            no_unicode_fonts: _,
            match_subject: _,
            match_ranges: _,
            random: _,
            timer: _,
            space_font: _,
            space_font_number: _,
            interword_spaces: _,
            special: _,
        } = a;
        // A DVI file contains the addresses of its earlier parts.
        check(*fixed_output == Some(true), "output is not PDF")?;
        check(!shipping && !b.shipping, "unfinished page")?;
        // The earlier run can supply a tail which never touched the timer.
        // Otherwise it needs the same logical starting point and no host time.
        let timer = last.rest.pdf.timer;
        check(
            timer == b.timer || (!timer.external && a.timer == b.timer),
            "PDF timer",
        )?;
        check(pages.len() == b.pages.len(), "number of pages")?;
        check(objects.len() == b.objects.len(), "number of PDF objects")?;
        same_fields!(
            a,
            b,
            fixed_output,
            page_objects,
            color_stacks,
            form_count,
            image_count,
            last_obj,
            last_xform,
            last_ximage,
            last_ximage_pages,
            last_ximage_colordepth,
            last_annot,
            numbers_links,
            last_x_pos,
            last_y_pos,
            snap_ref_v,
            retval,
            file_setup,
            place,
            matrix,
            saved_matrices,
            waiting_forms,
            running_links,
            info,
            catalog,
            open_action,
            names,
            trailer,
            trailer_id,
            map_changes,
            job_map,
            font_objects,
            font_attrs,
            included_chars,
            no_unicode_fonts,
            match_subject,
            match_ranges,
            random,
            space_font,
            space_font_number,
            interword_spaces,
            special,
        );
        check(same_arc(dests, &b.dests), "destinations")?;
        check(same_arc(referenced, &b.referenced), "used PDF objects")?;
        check(same_arc(written, &b.written), "written PDF objects")?;
        check(
            same_arc(glyph_to_unicode, &b.glyph_to_unicode),
            "Unicode values",
        )?;
        let keys = a.font_objects.keys().chain(a.font_attrs.keys());
        let mut keys = keys
            .chain(a.included_chars.keys())
            .chain(&a.no_unicode_fonts)
            .chain(&a.space_font_number)
            .chain(a.job_map.iter().flat_map(|job| &job.space_fonts));
        let same = keys.all(|&f| self.fonts.number(f) == f);
        check(same, "number of a font in the PDF file")?;
        let entries = outlines.len() == b.outlines.len() && outlines.iter().eq(b.outlines.iter());
        check(entries, "outline")?;
        let pictures = images.len() == b.images.len()
            && images
                .iter()
                .zip(&b.images)
                .all(|((key, x), (other, y))| key == other && x == y);
        check(pictures, "images")?;
        if last.rest.pdf.numbers_links {
            let spec = |state: &PdfState, link: Option<usize>| state.specs.get(link?).cloned();
            let (x, y) = (spec(a, *last_link), spec(b, b.last_link));
            let same = *numbers_links && self.optional_spec(x.as_ref(), y.as_ref());
            check(same, "number of a link")?;
        }
        check(open_links.len() == b.open_links.len(), "open links")?;
        for (x, y) in open_links.iter().zip(&b.open_links) {
            let own = OpenLink { spec: 0, ..*x } == OpenLink { spec: 0, ..*y };
            let spec = self.optional_spec(a.specs.get(x.spec), b.specs.get(y.spec));
            check(own && spec, "open link")?;
        }
        Ok(())
    }

    /// Compares the PDF objects as far as the document can ask for them. Returns the
    /// indices of those that differ in what only the PDF file shows.
    fn objects(&self) -> Result<Vec<usize>, &'static str> {
        let (a, b) = (&self.a.rest.pdf.objects, &self.b.rest.pdf.objects);
        let mut changed = Vec::new();
        for index in a.unshared(b) {
            let (Some(x), Some(y)) = (a.get(index), b.get(index)) else {
                continue;
            };
            match (x, y) {
                (Object::Form(x), Object::Form(y)) if !Arc::ptr_eq(x, y) => {
                    let size = (x.name, x.width, x.height, x.depth);
                    check(size == (y.name, y.width, y.height, y.depth), "form")?;
                    match (&x.contents, &y.contents) {
                        (Some(_), Some(_)) => {
                            if x != y {
                                changed.push(index);
                            }
                        }
                        (None, None) => {
                            let same = (&x.attr, &x.resources) == (&y.attr, &y.resources)
                                && self.nodes(x.list, y.list, &mut Places::new());
                            check(same, "form")?;
                        }
                        _ => return Err("form"),
                    }
                }
                (Object::Image(x), Object::Image(y)) if !Arc::ptr_eq(x, y) => {
                    let size = (x.name, x.width, x.height, x.depth, x.color_space);
                    let other = (y.name, y.width, y.height, y.depth, y.color_space);
                    check(size == other, "image")?;
                    if (&x.attr, x.gamma, &x.info) != (&y.attr, y.gamma, &y.info) {
                        changed.push(index);
                    }
                }
                (Object::Raw(x), Object::Raw(y)) => {
                    if !same_arc(x, y) {
                        changed.push(index);
                    }
                }
                (Object::Outline(x), Object::Outline(y)) => {
                    if !same_arc(x, y) {
                        changed.push(index);
                    }
                }
                (Object::Font(x), Object::Font(y)) => {
                    check(self.fonts.number(*x) == *y, "PDF object")?;
                }
                _ => check(x == y, "PDF object")?,
            }
        }
        Ok(changed)
    }

    // --- everything ----------------------------------------------------------------------

    fn state(&mut self, later: &[Snapshot], last: &Snapshot) -> Same {
        let Engine {
            config,
            unicode: _,
            #[cfg(feature = "luatex")]
            lua,
            #[cfg(feature = "luatex")]
            last_named_cs,
            host: _,
            pdf_cache: _,
            // The tables are not in `rest`.
            mem: _,
            org: _,
            eqtb: _,
            char_codes: _,
            hash: _,
            hash_bucket: _,
            str_pool: _,
            str_start: _,
            font_info: _,

            // Allocation of strings.
            pool_ptr: _,
            str_ptr: _,
            init_pool_ptr: _,
            init_str_ptr: _,

            name_of_file: _,
            buffer,
            first: _,
            last: _,
            max_buf_stack: _,
            term_in: _,
            term_out: _,
            log_file: _,
            selector: _,
            dig: _,
            tally: _,
            term_offset: _,
            file_offset: _,
            trick_buf: _,
            trick_count: _,
            first_count: _,

            interaction: _,
            deletions_allowed: _,
            set_box_allowed: _,
            error_count: _,
            // Limits an endless job.
            answer_count: _,
            has_closing_line: _,
            errors: _,
            message_start: _,
            help_line: _,
            use_err_help: _,
            ok_to_interrupt: _,
            arith_error: _,
            remainder: _,

            // Allocation of nodes.
            temp_ptr: _,
            lo_mem_max: _,
            mem_end: _,
            var_used: _,
            dyn_used: _,
            avail: _,
            free_nodes: _,

            // `show_box` sets these when it starts.
            font_in_short_display: _,
            depth_threshold: _,
            breadth_max: _,

            nest: _,
            cur_list: _,
            max_nest_stack: _,
            shown_mode: _,

            // `begin_diagnostic` sets it.
            old_setting: _,
            sys_time: _,
            sys_day: _,
            sys_month: _,
            sys_year: _,
            hash_used: _,
            no_new_control_sequence: _,
            cs_count: _,
            save_stack: _,
            save_ptr: _,
            max_save_stack: _,
            cur_level: _,
            cur_group: _,
            cur_boundary: _,
            mag_set: _,

            // The next token has not been read.
            cur_cmd: _,
            cur_chr: _,
            cur_cs: _,
            cur_tok: _,
            cur_org: _,

            input_stack,
            cur_input,
            max_in_stack: _,
            in_open: _,
            open_parens: _,
            default_encoding: _,
            input_file,
            line_org: _,
            history: _,
            warnings: _,
            line: _,
            line_stack: _,
            log_lines: _,
            term_lines: _,
            line_uses: _,
            line_shifts: _,
            level_start: _,
            scanner_status: _,
            // They belong to a scan in progress.
            warning_index: _,
            def_ref: _,
            param_stack,
            max_param_stack: _,
            align_state,
            base_ptr: _,
            par_loc: _,
            par_token: _,
            force_eof: _,
            cur_mark: _,
            class_marks: _,
            long_state: _,
            pstack: _,

            // Results of scanning.
            cur_val: _,
            cur_val_level: _,
            radix: _,
            cur_order: _,
            read_file,
            read_open: _,
            cond_ptr: _,
            if_limit: _,
            cur_if: _,
            if_line: _,
            skip_line: _,
            in_csname: _,

            // Parts of the last file name.
            cur_name: _,
            cur_area: _,
            cur_ext: _,
            area_delimiter: _,
            ext_delimiter: _,
            quoted_filename: _,
            name_in_progress: _,
            job_name,
            log_opened: _,
            output_file_name,
            log_name,

            fonts: _,
            #[cfg(feature = "opentype")]
            native_words,
            #[cfg(feature = "opentype")]
            unicode_line_breaks,
            #[cfg(feature = "opentype")]
            line_break_style,
            fmem_ptr: _,
            font_ptr: _,

            ship,

            // `hpack` and `vpack` set these when they start.
            total_stretch: _,
            total_shrink: _,
            last_badness: _,
            adjust_tail: _,
            pre_adjust_tail: _,
            pack_begin_line: _,

            // There is no formula in progress.
            cur_mlist: _,
            cur_style: _,
            cur_size: _,
            cur_mu: _,
            mlist_penalties: _,
            cur_f: _,
            cur_c: _,
            cur_i: _,

            // There is no alignment in progress.
            cur_align: _,
            cur_span: _,
            cur_loop: _,
            align_ptr,
            cur_head: _,
            cur_tail: _,

            // `line_break` sets these when it starts.
            just_box: _,
            par: _,
            hyphen: _,
            cur_lang: _,
            l_hyf: _,
            r_hyf: _,
            hyph,
            hyph_exc,
            trie_build,

            // The page builder sets these for each breakpoint.
            best_height_plus_depth: _,
            page_tail: _,
            page_contents: _,
            page_max_depth: _,
            best_page_break: _,
            least_page_cost: _,
            best_size: _,
            page_so_far: _,
            last_glue: _,
            last_penalty: _,
            last_kern: _,
            last_node_type: _,
            insert_penalties: _,
            output_active: _,
            disc_ptr: _,

            stop_requested: _,
            poll_count: _,
            expand_depth: _,
            quantity_depth: _,
            // Characters and boxes in progress in `main_control`.
            main_f: _,
            main_i: _,
            main_j: _,
            main_k: _,
            main_p: _,
            main_s: _,
            bchar: _,
            false_bchar: _,
            cancel_boundary: _,
            ins_disc: _,
            cur_l: _,
            cur_r: _,
            cur_q: _,
            lig_stack: _,
            ligature_present: _,
            lft_hit: _,
            rt_hit: _,
            cur_box: _,
            after_token,
            after_token_org: _,
            long_help_seen: _,
            format_ident: _,
            write_file: _,
            write_open: _,
            write_loc,

            outputs: _,
            own_file_uses: _,
            reads: _,
            origins: _,
            pdf: _,
        } = &*self.a.rest;
        let (a, b) = (&*self.a.rest, &*self.b.rest);
        check(Arc::ptr_eq(config, &b.config), "configuration")?;
        // A VM may retain closures and mutable tables after the last call.
        #[cfg(feature = "luatex")]
        check(
            lua.unused() && b.lua.unused() && *last_named_cs == b.last_named_cs,
            "Lua state",
        )?;
        same_fields!(
            a,
            b,
            term_in,
            selector,
            interaction,
            deletions_allowed,
            set_box_allowed,
            error_count,
            has_closing_line,
            use_err_help,
            ok_to_interrupt,
            arith_error,
            shown_mode,
            sys_time,
            sys_day,
            sys_month,
            sys_year,
            no_new_control_sequence,
            save_ptr,
            cur_level,
            cur_group,
            cur_boundary,
            mag_set,
            in_open,
            open_parens,
            default_encoding,
            scanner_status,
            par_loc,
            par_token,
            force_eof,
            read_open,
            if_limit,
            cur_if,
            in_csname,
            name_in_progress,
            log_opened,
            last_badness,
            adjust_tail,
            pre_adjust_tail,
            pack_begin_line,
            page_contents,
            page_max_depth,
            least_page_cost,
            best_size,
            page_so_far,
            last_penalty,
            last_kern,
            last_node_type,
            insert_penalties,
            output_active,
            expand_depth,
            quantity_depth,
            cancel_boundary,
            long_help_seen,
            write_open,
        );
        check(*align_ptr == NULL && b.align_ptr == NULL, "alignment")?;
        // Outside alignments only a small number would matter. Braces in skipped text
        // change it for good.
        let braces = *align_state == b.align_state || *align_state.min(&b.align_state) > 500_000;
        check(braces, "align_state")?;
        check(self.same_token(*after_token, b.after_token), "after_token")?;
        check(self.same_name(*write_loc, b.write_loc), "write_loc")?;
        for (s, t) in [
            (*job_name, b.job_name),
            (*output_file_name, b.output_file_name),
            (*log_name, b.log_name),
        ] {
            check(self.same_string(s, t), "name of the job")?;
        }
        let shipping = ship.total_pages == b.ship.total_pages
            && ship.dead_cycles == b.ship.dead_cycles
            && ship.doing_leaders == b.ship.doing_leaders;
        check(shipping, "state of \\shipout")?;
        #[cfg(feature = "opentype")]
        check(
            *unicode_line_breaks == b.unicode_line_breaks
                && *line_break_style == b.line_break_style,
            "Unicode line breaking",
        )?;
        #[cfg(feature = "opentype")]
        check(
            native_words.len() == b.native_words.len()
                && native_words
                    .unshared(&b.native_words)
                    .all(|i| native_words.get(i) == b.native_words.get(i)),
            "native words",
        )?;
        let patterns = same_arc(hyph, &b.hyph) && same_arc(hyph_exc, &b.hyph_exc);
        check(patterns, "hyphenation")?;
        let build = match (trie_build, &b.trie_build) {
            (Some(x), Some(y)) => same_arc(x, y),
            (x, y) => x.is_none() && y.is_none(),
        };
        check(build, "hyphenation patterns")?;

        self.fonts = FontPairs::new(self.a, self.b, later, last, &|s, t| self.same_string(s, t))?;
        check(input_stack.len() == b.input_stack.len(), "input stack")?;
        let levels = input_stack.iter().zip(&b.input_stack);
        for (x, y) in levels.chain([(cur_input, &b.cur_input)]) {
            check(self.input_level(x, y), "input stack")?;
            if x.state != TOKEN_LIST {
                let line = x.start.max(0) as usize..x.limit.max(-1).wrapping_add(1) as usize;
                let same = buffer.get(line.clone()) == b.buffer.get(line);
                check(same, "current line")?;
            }
        }
        check(param_stack.len() == b.param_stack.len(), "parameters")?;
        for (&p, &q) in param_stack.iter().zip(&b.param_stack) {
            check(self.tokens(p, q, &mut None), "parameter")?;
        }
        self.input_files(input_file, &b.input_file)?;
        self.input_files(read_file, &b.read_file)?;
        self.save_stack()?;
        self.pdf(last)?;
        self.marks()?;
        self.lists()?;
        check(self.same_line(a.if_line, b.if_line), "condition")?;
        self.equivalents()
    }
}

/// Names of the files of the job that have other contents in the two states.
fn changed_files(a: &Engine, b: &Engine) -> Result<Vec<String>, &'static str> {
    let mut changed = Vec::new();
    check(a.outputs.keys().eq(b.outputs.keys()), "files")?;
    for ((name, x), y) in a.outputs.iter().zip(b.outputs.values()) {
        if !same_arc(x, y) {
            changed.push(plain_name(name).to_owned());
        }
    }
    check(a.write_file.len() == b.write_file.len(), "open files")?;
    for files in a.write_file.iter().zip(&b.write_file) {
        match files {
            (Some(x), Some(y)) if x.name == y.name => {
                if x.data != y.data {
                    changed.push(plain_name(&x.name).to_owned());
                }
            }
            (None, None) => {}
            _ => return Err("open files"),
        }
    }
    let open = a.write_file.iter().flatten().map(|file| &file.name);
    let names: Vec<&str> = a
        .outputs
        .keys()
        .chain(open)
        .map(|s| plain_name(s))
        .collect();
    let is_single = |name: &String| names.iter().filter(|other| *other == name).count() == 1;
    check(changed.iter().all(is_single), "files")?;
    Ok(changed)
}

/// True if the job has read one of `files` between the states and not emptied it before.
fn has_read(files: &[String], before: &Snapshot, later: &Snapshot) -> bool {
    let since = &later.rest.own_file_uses[before.rest.own_file_uses.len()..];
    files.iter().any(|name| {
        let first = since.iter().find(|file| file.name == *name);
        first.is_some_and(|file| !file.emptied)
    })
}

/// What the job has written to `name`.
fn written<'a>(state: &'a Engine, name: &str) -> &'a [u8] {
    let mut open = state.write_file.iter().flatten();
    let open = open.find(|file| plain_name(&file.name) == name);
    let mut closed = state.outputs.iter();
    match open {
        Some(file) => &file.data,
        None => closed
            .find(|(other, _)| plain_name(other) == name)
            .map_or(&[], |(_, data)| data),
    }
}

/// Two states with the same future: one of the present run and one of the earlier.
pub(crate) struct Junction {
    now: Snapshot,
    before: Snapshot,
    fonts: FontPairs,
    lines: Vec<LineShift>,
    /// How the transcript and the text on the terminal change after the junction.
    log: NewText,
    terminal: NewText,
    /// PDF objects that only the file shows and that differ.
    objects: Vec<usize>,
    /// Files of the job that differ.
    files: Vec<String>,
    /// Closed files with their new contents.
    closed: Vec<[Arc<[u8]>; 2]>,
    /// So many of the later states come before a file that differs is read.
    usable: usize,
    whole: bool,
    /// The lengths of the files that the earlier run had read.
    lengths: Vec<usize>,
}

/// Decides whether `now` goes on like `before`. The earlier run went through the states
/// `later` until its end, `last`. `files` gives the present contents of a file that it
/// read later.
pub(crate) fn compare(
    now: &Snapshot,
    before: &Snapshot,
    later: &[Snapshot],
    last: &Snapshot,
    files: &mut dyn FnMut(&ReadRecord) -> Option<Arc<[u8]>>,
) -> Result<Junction, &'static str> {
    let (reads, earlier, all) = (now.reads(), before.reads(), last.reads());
    check(reads.len() == earlier.len(), "number of files read")?;
    for ((x, y), end) in reads.iter().zip(earlier).zip(all) {
        let same = x.name == y.name && x.kind == y.kind && x.data.is_some() == y.data.is_some();
        check(same, "names of files read")?;
        let (Some(new), Some(old)) = (&x.data, &end.data) else {
            continue;
        };
        if end.consumed != y.consumed {
            // The rest of this file is still to come.
            let rest = new
                .get(x.consumed..)
                .is_some_and(|rest| old.get(y.consumed..).is_some_and(|other| rest == other));
            check(rest, "rest of a file")?;
        }
    }
    let mut pair = Pair::new(now, before, all);
    pair.state(later, last)?;
    let lines = pair.line_shifts()?;
    let (after, end) = (&*before.rest, &*last.rest);
    if !lines.is_empty() {
        let used =
            |file: u32| uses_of_file(&after.line_uses, file) != uses_of_file(&end.line_uses, file);
        let used = used(0) || lines.iter().any(|shift| used(shift.file));
        check(!used, "use of a line number")?;
        check(after.line_shifts.len() < 50, "many changes of the lines")?;
    }
    let width = after.config.max_print_line as usize;
    let engine = &*now.rest;
    let log = NewText::new(
        PrintedPlace::new(&after.log_file, after.file_offset),
        PrintedPlace::new(&engine.log_file, engine.file_offset),
        (&end.log_file, &end.log_lines),
        &lines,
        width,
    )?;
    let terminal = NewText::new(
        PrintedPlace::new(&after.term_out, after.term_offset),
        PrintedPlace::new(&engine.term_out, engine.term_offset),
        (&end.term_out, &end.term_lines),
        &lines,
        width,
    )?;
    let objects = pair.objects()?;
    for &index in &objects {
        // The later pages must not have changed it once more.
        let same = before.rest.pdf.objects.get(index) == last.rest.pdf.objects.get(index);
        check(same, "changed PDF object")?;
    }
    for record in &all[earlier.len()..] {
        let present = files(record);
        check(record.is_still_valid(present.as_ref()), "file read later")?;
    }
    let changed = changed_files(&now.rest, &before.rest)?;
    let states = later.iter().chain([last]);
    let same = states.take_while(|state| !has_read(&changed, before, state));
    let same = same.count();
    Ok(Junction {
        now: now.clone(),
        before: before.clone(),
        fonts: pair.fonts,
        lines,
        log,
        terminal,
        objects,
        files: changed,
        closed: Vec::new(),
        usable: same.min(later.len()),
        whole: same > later.len(),
        lengths: earlier
            .iter()
            .zip(all)
            .map(|(_, end)| length(end))
            .collect(),
    })
}

impl Junction {
    /// Makes `later`, a state of the earlier run after the junction, one of the
    /// present run.
    pub(crate) fn carry_over(
        &mut self,
        later: &mut Snapshot,
        origins: &mut crate::origin::OriginTable,
        files: &mut dyn FnMut(&ReadRecord) -> Option<Arc<[u8]>>,
    ) {
        self.fonts.add_to(later);
        let (now, before) = (&*self.now.rest, &*self.before.rest);
        let later = &mut *later.rest;
        let log = before.log_file.len();
        if later.message_start >= log {
            later.message_start = self.log.place(later.message_start);
        } else {
            later.message_start = now.message_start;
        }
        let (text, lines) = (&mut later.log_file, &mut later.log_lines);
        later.file_offset += self.log.apply(text, lines, &now.log_file, &now.log_lines);
        let (text, lines) = (&mut later.term_out, &mut later.term_lines);
        later.term_offset += self
            .terminal
            .apply(text, lines, &now.term_out, &now.term_lines);
        // Only the terminal can tell a run without errors from others: it ends with a
        // reference to the transcript. Nobody reads it in a session.
        let since = if later.errors.len() > before.errors.len() {
            later.history
        } else if later.warnings > before.warnings {
            WARNING_ISSUED
        } else {
            SPOTLESS
        };
        later.history = now.history.max(since);
        later.warnings = later.warnings - before.warnings + now.warnings;
        for error in &mut later.errors[before.errors.len()..] {
            self.move_error(error, &later.log_file);
        }
        replace_start(&mut later.errors, before.errors.len(), &now.errors);
        let count = later.line_uses.len().max(now.line_uses.len());
        later.line_uses.resize(count, 0);
        for (file, uses) in (0..).zip(&mut later.line_uses) {
            *uses -= uses_of_file(&before.line_uses, file);
            *uses += uses_of_file(&now.line_uses, file);
        }
        later.line_shifts.extend_from_slice(&self.lines);
        later.answer_count = later.answer_count - before.answer_count + now.answer_count;
        if later.pdf.timer == before.pdf.timer {
            later.pdf.timer = now.pdf.timer;
        }

        let pages = now.pdf.pages.unshared(&before.pdf.pages);
        let changed: Vec<usize> = pages
            .filter(
                |&index| match (now.pdf.pages.get(index), before.pdf.pages.get(index)) {
                    (Some(x), Some(y)) => !Arc::ptr_eq(x, y),
                    _ => false,
                },
            )
            .collect();
        for index in changed {
            if let (Some(place), Some(page)) =
                (later.pdf.pages.get_mut(index), now.pdf.pages.get(index))
            {
                *place = self.with_own_fonts(page, place);
            }
        }
        for &index in &self.objects {
            if let (Some(place), Some(object)) =
                (later.pdf.objects.get_mut(index), now.pdf.objects.get(index))
            {
                *place = object.clone();
                if let (Object::Form(form), false) = (place, self.fonts.are_the_same()) {
                    let form = Arc::make_mut(form);
                    form.contents = form.contents.as_ref().map(|page| self.renumber(page));
                }
            }
        }

        // How far the positions in each file have moved.
        let mut moved: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
        for (index, record) in later.reads.iter_mut().enumerate() {
            let (Some(x), Some(y)) = (now.reads.get(index), before.reads.get(index)) else {
                record.data = files(record);
                continue;
            };
            if record.consumed == usize::MAX {
                // Its end has been seen, or perhaps only that of the older contents.
            } else if record.consumed == y.consumed {
                record.consumed = x.consumed;
            } else {
                record.consumed = record.consumed - y.consumed + x.consumed;
            }
            record.data.clone_from(&x.data);
            moved.insert(index, (self.lengths[index], length(x)));
        }
        for file in later
            .input_file
            .iter_mut()
            .chain(later.read_file.iter_mut())
            .flatten()
        {
            let Some(index) = file.record else { continue };
            let Some(data) = later
                .reads
                .get(index)
                .and_then(|record| record.data.clone())
            else {
                continue;
            };
            if Arc::ptr_eq(&data, &file.data) {
                continue;
            }
            if let Some(&(old, new)) = moved.get(&index) {
                // The rest of the file is the same, so count from its end.
                file.pos = (file.pos + new).saturating_sub(old);
            }
            if file.org_base != 0 {
                file.org_base = origins.open(&file.path, &data);
            }
            file.data = data;
        }
        self.carry_over_files(later);
    }
}

impl Junction {
    /// The number of later states, without the last one, that can be carried over.
    pub(crate) fn usable(&self) -> usize {
        self.usable
    }

    /// True if the last state can be carried over as well.
    pub(crate) fn is_whole(&self) -> bool {
        self.whole
    }

    fn carry_over_files(&mut self, later: &mut Engine) {
        let (now, before) = (&*self.now.rest, &*self.before.rest);
        let since = before.own_file_uses.len();
        for name in &self.files {
            let is_same = |other: &str| plain_name(other) == name;
            let mut uses = later.own_file_uses[since..].iter();
            if uses.any(|file| is_same(&file.name)) {
                // It was emptied.
                continue;
            }
            let (new, old) = (written(now, name), written(before, name).len());
            let mut open = later.write_file.iter_mut().flatten();
            let mut closed = later.outputs.iter_mut();
            if let Some(file) = open.find(|file: &&mut OutFile| is_same(&file.name)) {
                file.data.splice(..old, new.iter().copied());
            } else if let Some((_, data)) = closed.find(|(other, _)| is_same(other)) {
                let mut known = self.closed.iter();
                let known = known.find(|[other, _]| Arc::ptr_eq(other, data));
                let known = known.map(|[_, new]| new.clone());
                let text = known.unwrap_or_else(|| {
                    let text: Arc<[u8]> = [new, &data[old..]].concat().into();
                    self.closed.push([data.clone(), text.clone()]);
                    text
                });
                *data = text;
            }
        }
        replace_start(&mut later.own_file_uses, since, &now.own_file_uses);
    }

    /// An error after the junction.
    fn move_error(&self, error: &mut ErrorRecord, log: &[u8]) {
        let line = Line {
            number: error.line,
            file: error.place.file,
        };
        error.line = line.after(&self.lines).number;
        let place = &mut error.place;
        if place.message_end > 0 {
            place.start = self.log.place(place.start);
            place.message_end = self.log.place(place.message_end);
            place.end = self.log.place(place.end);
            if !self.lines.is_empty() {
                error.read(log);
            }
        }
    }

    /// True if some fonts have other numbers in the earlier run.
    pub(crate) fn renumbers_fonts(&self) -> bool {
        !self.fonts.are_the_same()
    }

    /// A page of the present run in the place of `old`.
    fn with_own_fonts(&self, page: &Arc<Page>, old: &Arc<Page>) -> Arc<Page> {
        if self.fonts.are_the_same() {
            return page.clone();
        }
        let page = self.renumber(page);
        if page == *old { old.clone() } else { page }
    }

    fn renumber(&self, page: &Arc<Page>) -> Arc<Page> {
        let mut page = Page::clone(page);
        for op in &mut page.ops {
            if let PageOp::Chars { font, .. } = op {
                *font = self.fonts.number(*font);
            }
        }
        Arc::new(page)
    }
}

fn length(file: &ReadRecord) -> usize {
    file.data.as_ref().map_or(0, |data| data.len())
}

/// Replaces the first `count` elements.
fn replace_start<T: Clone>(list: &mut Vec<T>, count: usize, start: &[T]) {
    let rest = list.split_off(count.min(list.len()));
    list.clear();
    list.reserve(start.len() + rest.len());
    list.extend_from_slice(start);
    list.extend(rest);
}
