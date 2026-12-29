//! Additions of e-TeX to the tracing of groups, conditionals and assignments.
//!
//! The save stack knows for every group where it was entered: the boundary entry
//! of the save stack (274) has an unused field, which holds the line and the
//! depth of the semantic nest at that time. For groups and conditionals that end
//! in another file, every input level knows the innermost group and conditional
//! at the time it was opened.

use crate::constants::*;
use crate::extcodes::*;
use crate::lines::Line;
use crate::state::*;

/// An open group as seen from the save stack.
#[derive(Clone, Copy)]
pub(crate) struct OpenGroup {
    /// `SIMPLE_GROUP` and so on, or `BOTTOM_LEVEL`.
    kind: i32,
    level: i32,
    /// Index of the boundary entry.
    boundary: i32,
}

/// An open conditional.
#[derive(Clone, Copy)]
struct OpenCondition {
    limit: i32,
    /// The modifier of the command `if_test`.
    test: i32,
    line: Line,
    /// The entry of the condition stack that describes the next outer level.
    outer: Ptr,
}

/// The innermost group and conditional at the time an input level was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenedInside {
    /// `cur_level`
    pub level: i32,
    /// `cond_ptr`
    pub condition: Ptr,
}

impl Engine {
    // --- groups ----------------------------------------------------------------

    /// What the boundary entry of a new group remembers.
    pub(crate) fn group_start(&mut self) -> EqEntry {
        let mut entry = EqEntry {
            level: self.nest.len() as u16,
            ..EqEntry::default()
        };
        entry.set_line(self.current_line());
        entry
    }

    fn innermost_group(&self) -> OpenGroup {
        OpenGroup {
            kind: self.cur_group,
            level: self.cur_level - LEVEL_ONE,
            boundary: self.cur_boundary,
        }
    }

    fn enclosing_group(&mut self, group: OpenGroup) -> OpenGroup {
        let entry = *self.save_entry(group.boundary);
        OpenGroup {
            kind: entry.level,
            level: group.level - 1,
            boundary: entry.index,
        }
    }

    /// The line on which the group was entered.
    fn group_line(&mut self, group: OpenGroup) -> Line {
        self.save_entry(group.boundary).old.line()
    }

    /// Prints for example `simple group (level 1)`.
    fn print_group(&mut self, group: OpenGroup) {
        let name = match group.kind {
            BOTTOM_LEVEL => return self.print_s("bottom level"),
            SIMPLE_GROUP => "simple",
            HBOX_GROUP => "hbox",
            ADJUSTED_HBOX_GROUP => "adjusted hbox",
            VBOX_GROUP => "vbox",
            VTOP_GROUP => "vtop",
            ALIGN_GROUP => "align",
            NO_ALIGN_GROUP => "no align",
            OUTPUT_GROUP => "output",
            MATH_GROUP => "math",
            DISC_GROUP => "disc",
            INSERT_GROUP => "insert",
            VCENTER_GROUP => "vcenter",
            MATH_CHOICE_GROUP => "math choice",
            SEMI_SIMPLE_GROUP => "semi simple",
            MATH_SHIFT_GROUP => "math shift",
            _ => "math left",
        };
        self.print_s(name);
        self.print_s(" group (level ");
        self.print_int(group.level);
        self.print_char(i32::from(b')'));
    }

    fn print_entered_at_line(&mut self, line: Line) {
        if line.number != 0 {
            self.print_s(" entered at line ");
            self.print_line(line);
        }
    }

    /// `\tracinggroups`: the current group has just been entered.
    pub(crate) fn trace_group_start(&mut self) {
        self.begin_diagnostic();
        self.print_s("{entering ");
        self.print_group(self.innermost_group());
        if self.line != 0 {
            self.print_s(" at line ");
            let line = self.current_line();
            self.print_line(line);
        }
        self.print_char(i32::from(b'}'));
        self.end_diagnostic(false);
    }

    /// The end of a group, called by `unsave` when its values are restored and the
    /// group is still the current one, but `cur_level` is the outer level.
    pub(crate) fn note_group_end(&mut self) {
        let group = OpenGroup {
            level: self.cur_level,
            ..self.innermost_group()
        };
        if self.tracing_groups() > 0 {
            self.begin_diagnostic();
            self.print_s("{leaving ");
            self.print_group(group);
            let line = self.group_line(group);
            self.print_entered_at_line(line);
            self.print_char(i32::from(b'}'));
            self.end_diagnostic(false);
        }
        // `cur_level` is the level outside of the group by now.
        if self.opened_inside(self.in_open as usize).level > self.cur_level {
            self.report_group_of_other_file(group);
        }
    }

    /// The groups and conditionals around the input level `n`.
    fn opened_inside(&self, n: usize) -> OpenedInside {
        self.level_start.get(n).copied().unwrap_or_default()
    }

    /// The current group was not entered in the current file: forgets it for all
    /// input levels inside of it, and gives a warning.
    fn report_group_of_other_file(&mut self, group: OpenGroup) {
        let mut in_file = false;
        for n in (1..=self.in_open as usize).rev() {
            if self.opened_inside(n).level <= self.cur_level {
                break;
            }
            self.level_start[n].level = self.cur_level;
            in_file |= self.is_file_level(n);
        }
        if in_file && self.tracing_nesting() > 0 {
            self.print_nl("Warning: end of ");
            self.print_group(group);
            let line = self.group_line(group);
            self.print_entered_at_line(line);
            self.finish_nesting_warning(" of a different file");
        }
    }

    /// Is the input level `n` a file or a text of `\scantokens`?
    fn is_file_level(&self, n: usize) -> bool {
        self.input_file.get(n).is_some_and(Option::is_some)
    }

    fn finish_nesting_warning(&mut self, end: &str) {
        self.print_s(end);
        self.print_ln();
        if self.tracing_nesting() > 1 {
            self.show_context();
        }
        if self.history == SPOTLESS {
            self.history = WARNING_ISSUED;
        }
    }

    /// Lists the open groups from the inside to the outside.
    pub(crate) fn show_save_groups(&mut self) {
        self.print_nl("");
        self.print_ln();
        let mut group = self.innermost_group();
        let mut inner = BOTTOM_LEVEL;
        while group.kind != BOTTOM_LEVEL {
            self.print_nl("### ");
            self.print_group(group);
            let line = self.group_line(group);
            self.print_entered_at_line(line);
            self.print_s(" (");
            self.print_group_opening(group, inner);
            self.print_char(i32::from(b')'));
            inner = group.kind;
            group = self.enclosing_group(group);
        }
        self.print_nl("### ");
        self.print_group(group);
    }

    /// Shows how the group began; `inner` is the type of the next group in it.
    fn print_group_opening(&mut self, group: OpenGroup, inner: i32) {
        let outer = self.enclosing_group(group);
        let start = self.save_entry(group.boundary).old;
        let list = match self.nest.get(usize::from(start.level)) {
            Some(list) => *list,
            None => self.cur_list,
        };
        match group.kind {
            SEMI_SIMPLE_GROUP => self.print_esc("begingroup"),
            HBOX_GROUP | ADJUSTED_HBOX_GROUP => {
                self.print_box_opening("hbox", group.boundary, list.mode);
            }
            VBOX_GROUP => self.print_box_opening("vbox", group.boundary, list.mode),
            VTOP_GROUP => self.print_box_opening("vtop", group.boundary, list.mode),
            ALIGN_GROUP if self.is_align_entry(outer) => {
                if inner == NO_ALIGN_GROUP {
                    self.print_esc("cr");
                } else {
                    self.print_s("align entry");
                }
            }
            ALIGN_GROUP => {
                self.print_esc(if list.mode == -VMODE {
                    "halign"
                } else {
                    "valign"
                });
                self.print_box_spec(group.boundary);
            }
            NO_ALIGN_GROUP => self.print_esc("noalign{"),
            OUTPUT_GROUP => self.print_esc("output{"),
            DISC_GROUP => self.print_group_after_parts("discretionary", group.boundary),
            MATH_CHOICE_GROUP => self.print_group_after_parts("mathchoice", group.boundary),
            // pdfTeX prints a wrong number here since the save stack also says
            // whether the material goes before the line (`\vadjust pre`).
            INSERT_GROUP => self.print_esc("insert0{"),
            VCENTER_GROUP => {
                self.print_esc("vcenter");
                self.print_box_spec(group.boundary);
            }
            MATH_SHIFT_GROUP if outer.kind == MATH_SHIFT_GROUP => {
                let code = self.save_entry(group.boundary - 1).index;
                self.print_cmd_chr(EQ_NO, code);
            }
            MATH_SHIFT_GROUP if list.mode == MMODE => self.print_s("$$"),
            MATH_SHIFT_GROUP => self.print_char(i32::from(b'$')),
            MATH_LEFT_GROUP => {
                let delimiter = list.delim_ptr;
                let middle = delimiter != NULL && self.type_(delimiter) == RIGHT_NOAD;
                self.print_esc(if middle { "middle" } else { "left" });
            }
            _ => self.print_char(i32::from(b'{')),
        }
    }

    /// Every alignment has two groups: one around all of it, one for an entry. So
    /// the number of groups around an entry, up to one of another kind, is odd.
    fn is_align_entry(&mut self, mut outer: OpenGroup) -> bool {
        let mut is_entry = false;
        while outer.kind == ALIGN_GROUP {
            is_entry = !is_entry;
            outer = self.enclosing_group(outer);
        }
        is_entry
    }

    /// The use of a box and the beginning of the box. The three entries below the
    /// boundary come from sections 1083 and 645.
    fn print_box_opening(&mut self, name: &str, boundary: i32, mode: i32) {
        let context = self.save_entry(boundary - 3).index;
        if context < BOX_FLAG {
            if context != 0 {
                self.print_esc(match (mode.abs() == VMODE, context > 0) {
                    (true, true) => "moveright",
                    (true, false) => "moveleft",
                    (false, true) => "lower",
                    (false, false) => "raise",
                });
                self.print_scaled(context.wrapping_abs());
                self.print_s("pt");
            }
        } else if context < SHIP_OUT_FLAG {
            let mut n = context - BOX_FLAG;
            if n >= MAX_REGISTERS {
                self.print_esc("global");
                n -= MAX_REGISTERS;
            }
            self.print_esc("setbox");
            self.print_int(n);
            self.print_char(i32::from(b'='));
        } else if context == SHIP_OUT_FLAG {
            self.print_esc("shipout");
        } else {
            self.print_cmd_chr(LEADER_SHIP, context - LEADER_FLAG + A_LEADERS);
        }
        self.print_esc(name);
        self.print_box_spec(boundary);
    }

    /// ` to3.0pt{` and the like. pdfTeX does not mention a dimension of zero.
    fn print_box_spec(&mut self, boundary: i32) {
        let amount = self.save_entry(boundary - 1).index;
        let code = self.save_entry(boundary - 2).index;
        if amount != 0 {
            self.print_s(if code == EXACTLY { " to" } else { " spread" });
            self.print_scaled(amount);
            self.print_s("pt");
        }
        self.print_char(i32::from(b'{'));
    }

    /// Part `n` of `\discretionary` or `\mathchoice`.
    fn print_group_after_parts(&mut self, name: &str, boundary: i32) {
        let parts = self.save_entry(boundary - 1).index;
        self.print_esc(name);
        for _ in 0..parts {
            self.print_s("{}");
        }
        self.print_char(i32::from(b'{'));
    }

    // --- conditionals ------------------------------------------------------------

    /// The innermost conditional; its description is in variables of the engine.
    fn innermost_condition(&self) -> OpenCondition {
        OpenCondition {
            limit: self.if_limit,
            test: self.cur_if,
            line: self.if_line,
            outer: self.cond_ptr,
        }
    }

    fn enclosing_condition(&self, condition: OpenCondition) -> OpenCondition {
        let p = condition.outer;
        OpenCondition {
            limit: self.type_(p),
            test: self.subtype(p),
            line: self.condition_line(p),
            outer: self.link(p),
        }
    }

    /// `\currentiflevel`
    pub(crate) fn condition_level(&self) -> i32 {
        let mut level = 0;
        let mut p = self.cond_ptr;
        while p != NULL {
            level += 1;
            p = self.link(p);
        }
        level
    }

    /// `\currentiftype`: negative for a reversed test.
    pub(crate) fn condition_type(&self) -> i32 {
        if self.cond_ptr == NULL {
            0
        } else if self.cur_if < UNLESS_CODE {
            self.cur_if + 1
        } else {
            UNLESS_CODE - self.cur_if - 1
        }
    }

    /// `\currentifbranch`: 1 for the first branch, -1 after `\else`, 0 while the
    /// test is evaluated.
    pub(crate) fn condition_branch(&self) -> i32 {
        match self.if_limit {
            OR_CODE | ELSE_CODE => 1,
            FI_CODE => -1,
            _ => 0,
        }
    }

    fn print_entered_on_line(&mut self, line: Line) {
        if line.number != 0 {
            self.print_s(" entered on line ");
            self.print_line(line);
        }
    }

    fn print_condition(&mut self, condition: OpenCondition) {
        self.print_cmd_chr(IF_TEST, condition.test);
        if condition.limit == FI_CODE {
            self.print_esc("else");
        }
        self.print_entered_on_line(condition.line);
    }

    /// `\showifs`
    pub(crate) fn show_conditions(&mut self) {
        self.print_nl("");
        self.print_ln();
        if self.cond_ptr == NULL {
            self.print_nl("### ");
            self.print_s("no active conditionals");
            return;
        }
        let mut condition = self.innermost_condition();
        for level in (1..=self.condition_level()).rev() {
            self.print_nl("### level ");
            self.print_int(level);
            self.print_s(": ");
            self.print_condition(condition);
            condition = self.enclosing_condition(condition);
        }
    }

    /// The part of the trace of a test, `\or`, `\else` or `\fi` that
    /// `\tracingifs` adds: which conditional it belongs to.
    pub(crate) fn print_condition_trace(&mut self) {
        self.print_s(": ");
        let mut level = self.condition_level();
        let line = if self.cur_cmd == FI_OR_ELSE {
            self.print_cmd_chr(IF_TEST, self.cur_if);
            self.print_char(i32::from(b' '));
            self.if_line
        } else {
            level += 1;
            self.current_line()
        };
        self.print_s("(level ");
        self.print_int(level);
        self.print_char(i32::from(b')'));
        self.print_entered_on_line(line);
    }

    /// Called before the innermost conditional ends: if it was not started in the
    /// current file, forgets it for all input levels inside of it and gives a
    /// warning.
    pub(crate) fn note_condition_end(&mut self) {
        let condition = self.innermost_condition();
        let p = condition.outer;
        let mut in_file = false;
        for n in (1..=self.in_open as usize).rev() {
            if p == NULL || self.opened_inside(n).condition != p {
                break;
            }
            self.level_start[n].condition = self.link(p);
            in_file |= self.is_file_level(n);
        }
        if in_file && self.tracing_nesting() > 0 {
            self.print_nl("Warning: end of ");
            self.print_cmd_chr(IF_TEST, condition.test);
            self.print_entered_on_line(condition.line);
            self.finish_nesting_warning(" of a different file");
        }
    }

    // --- files --------------------------------------------------------------------

    /// Remembers the groups and conditionals around the new input level.
    pub(crate) fn note_level_start(&mut self) {
        let n = self.in_open as usize;
        if self.level_start.len() <= n {
            self.level_start.resize(n + 1, OpenedInside::default());
        }
        self.level_start[n] = OpenedInside {
            level: self.cur_level,
            condition: self.cond_ptr,
        };
    }

    /// `\tracingnesting` at the end of a file: warns about the groups and
    /// conditionals that were started in the file and are still open.
    pub(crate) fn report_open_nesting(&mut self) {
        let start = self.opened_inside(self.in_open as usize);
        let mut group = self.innermost_group();
        let mut condition = self.innermost_condition();
        if start.level == self.cur_level && start.condition == condition.outer {
            return;
        }
        while group.level > start.level - LEVEL_ONE {
            self.print_nl("Warning: end of file when ");
            self.print_group(group);
            let line = self.group_line(group);
            self.print_entered_at_line(line);
            self.print_s(" is incomplete");
            group = self.enclosing_group(group);
        }
        while condition.outer != start.condition && condition.outer != NULL {
            self.print_nl("Warning: end of file when ");
            self.print_condition(condition);
            self.print_s(" is incomplete");
            condition = self.enclosing_condition(condition);
        }
        self.finish_nesting_warning("");
    }

    // --- assignments --------------------------------------------------------------

    /// `\tracingassigns`: the entry `p` of the table of equivalents before or after
    /// an assignment.
    #[inline]
    pub(crate) fn trace_assignment(&mut self, p: Ptr, what: &str) {
        if self.tracing_assigns() > 0 {
            self.restore_trace(p, what);
        }
    }
}
