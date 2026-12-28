//! TeX--XeT: text in two directions, a part of e-TeX.
//!
//! `\beginL`, `\endL`, `\beginR` and `\endR` put math nodes into a horizontal
//! list. Together with the nodes around formulas they mark nested segments:
//! an even subtype opens a segment, an odd one closes it. Three things depend on
//! them:
//!
//! - `hpack` repairs lists whose segments are not nested properly.
//! - The line breaker closes the open segments at the end of a line and opens
//!   them again in the next line, also behind a display.
//! - Before a page is shipped out, `page_out` puts right-to-left text into the
//!   order in which it appears on the page. The code that writes pages then
//!   works from left to right as always.

use crate::constants::*;
use crate::state::*;

/// Segments of a formula, which was split by a line break.
pub const BEGIN_M_CODE: i32 = 2;
pub const END_M_CODE: i32 = 3;
/// `subtype` of leaders in right-to-left text. The `stretch` field of their glue is
/// the space to the left of the first box, `shrink` the space between two boxes.
pub const RIGHT_LEADERS: i32 = X_LEADERS + 1;
/// `subtype` of aligned leaders in left-to-right text within right-to-left text, with
/// the same fields.
pub const LEFT_LEADERS: i32 = X_LEADERS + 2;
/// `subtype` of a vertical box in right-to-left text. Its reference point is at the
/// right edge, where rules end and whatsits are.
pub const RIGHT_VBOX: i32 = 1;

/// What the segments of a kind contain: `subtype / 4` of their nodes.
const MATH_SEGMENT: i32 = 0;
const RIGHT_TO_LEFT: i32 = 2;

fn odd(n: i32) -> bool {
    n % 2 != 0
}

fn kind_of(subtype: i32) -> i32 {
    subtype / 4
}

fn begin_code(kind: i32) -> i32 {
    4 * kind + BEGIN_M_CODE
}

fn end_code(kind: i32) -> i32 {
    4 * kind + END_M_CODE
}

fn is_end(subtype: i32) -> bool {
    odd(subtype)
}

/// Whether a formula starts (`Some(true)`) or ends (`Some(false)`) at a math node
/// with this subtype.
pub(crate) fn formula_boundary(subtype: i32) -> Option<bool> {
    (kind_of(subtype) == MATH_SEGMENT).then(|| !is_end(subtype))
}

/// Numbers of segments without an end and of ends without a segment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SegmentProblems {
    missing: i32,
    extra: i32,
}

impl SegmentProblems {
    fn add(&mut self, other: Self) {
        self.missing += other.missing;
        self.extra += other.extra;
    }
}

/// The segments that are open at a place in a list, and the errors so far.
#[derive(Debug, Default)]
pub(crate) struct Segments {
    open: Vec<i32>,
    problems: SegmentProblems,
}

/// A segment while a list is being put into its visible order.
struct Run {
    kind: i32,
    right_to_left: bool,
    /// This run or one around it is right-to-left text.
    turned: bool,
    /// The nodes in the direction of the segment.
    nodes: Vec<Ptr>,
}

// --- lists and paragraphs ---------------------------------------------------------

impl Engine {
    /// True if the direction commands have an effect.
    #[inline]
    pub(crate) fn directions_enabled(&self) -> bool {
        self.config.extended && self.texxet_state() > 0
    }

    /// `\beginL` and its relatives in horizontal mode.
    pub(crate) fn append_direction(&mut self) -> R {
        if self.directions_enabled() {
            let p = self.new_math(0, self.cur_chr);
            self.tail_append(p);
            return Ok(());
        }
        self.print_err("Improper ");
        self.print_cmd_chr(self.cur_cmd, self.cur_chr);
        self.help(&["Sorry, this optional e-TeX feature has been disabled."]);
        self.error()
    }

    /// Checks the math node `p` of a list that is being packaged. The end of a
    /// segment that is not open becomes a kern.
    pub(crate) fn check_segment(&mut self, p: Ptr, segments: &mut Segments) {
        let subtype = self.subtype(p);
        let kind = kind_of(subtype);
        if !is_end(subtype) {
            segments.open.push(kind);
        } else if segments.open.last() == Some(&kind) {
            segments.open.pop();
        } else {
            segments.problems.extra += 1;
            self.set_type(p, KERN_NODE);
            self.set_subtype(p, EXPLICIT);
        }
    }

    /// Closes the segments that are open at the end of the packaged box `r`. True
    /// if the list was not in order.
    pub(crate) fn finish_segments(&mut self, r: Ptr, mut segments: Segments) -> bool {
        if !segments.open.is_empty() {
            let mut tail = r + LIST_OFFSET;
            while self.link(tail) != NULL {
                tail = self.link(tail);
            }
            while let Some(kind) = segments.open.pop() {
                segments.problems.missing += 1;
                let end = self.new_math(0, end_code(kind));
                self.set_link(tail, end);
                tail = end;
            }
        }
        if segments.problems == SegmentProblems::default() {
            return false;
        }
        self.print_ln();
        self.print_segment_problems(segments.problems);
        true
    }

    /// The message ends before its closing parenthesis.
    fn print_segment_problems(&mut self, problems: SegmentProblems) {
        self.print_nl("\\endL or \\endR problem (");
        self.print_int(problems.missing);
        self.print_s(" missing, ");
        self.print_int(problems.extra);
        self.print_s(" extra");
    }

    /// Keeps the list of open segments of a paragraph up to date at the math node
    /// `p`. The list hangs on `cur_list`, innermost segment first.
    pub(crate) fn follow_segment(&mut self, p: Ptr) -> R {
        let subtype = self.subtype(p);
        let kind = kind_of(subtype);
        let top = self.cur_list.open_segments;
        if !is_end(subtype) {
            let entry = self.get_avail();
            self.set_info(entry, kind);
            self.set_link(entry, top);
            self.cur_list.open_segments = entry;
        } else if top != NULL && self.info(top) == kind {
            self.cur_list.open_segments = self.link(top);
            self.free_avail(top);
        }
        Ok(())
    }

    /// Forgets the open segments at the end of a paragraph.
    pub(crate) fn forget_segments(&mut self) {
        self.flush_list(self.cur_list.open_segments);
        self.cur_list.open_segments = NULL;
    }

    /// Opens the open segments again at the start of the line behind `TEMP_HEAD`.
    pub(crate) fn reopen_segments(&mut self) {
        let mut segment = self.cur_list.open_segments;
        while segment != NULL {
            let begin = self.new_math(0, begin_code(self.info(segment)));
            self.set_link(begin, self.link(TEMP_HEAD));
            self.set_link(TEMP_HEAD, begin);
            segment = self.link(segment);
        }
    }

    /// Follows the segments from node `p` to the end of the line at `last` (`NULL`
    /// for the end of the list). Returns the node in front of `last`, if `p` is
    /// not itself the last node.
    pub(crate) fn follow_line(&mut self, mut p: Ptr, last: Ptr) -> R<Ptr> {
        let mut previous = NULL;
        while p != NULL {
            if !self.is_char_node(p) && self.type_(p) == MATH_NODE {
                self.follow_segment(p)?;
            }
            if p == last {
                break;
            }
            previous = p;
            p = self.link(p);
        }
        Ok(previous)
    }

    /// Inserts the ends of all open segments behind node `q`; returns the last one.
    pub(crate) fn close_segments(&mut self, mut q: Ptr) -> Ptr {
        let mut segment = self.cur_list.open_segments;
        while segment != NULL {
            let end = self.new_math(0, end_code(self.info(segment)));
            self.set_link(end, self.link(q));
            self.set_link(q, end);
            q = end;
            segment = self.link(segment);
        }
        q
    }

    /// The last node of the current list for `\lastskip`, `\unskip`, `\lastbox` and
    /// so on: they do not see the end of a formula that a line break has added.
    pub(crate) fn last_item(&self) -> Ptr {
        let tail = self.cur_list.tail;
        if self.config.extended
            && !self.is_char_node(tail)
            && self.type_(tail) == MATH_NODE
            && self.subtype(tail) == END_M_CODE
        {
            self.node_before(tail).unwrap_or(tail)
        } else {
            tail
        }
    }

    /// Takes the `last_item` out of the current list, together with the nodes of a
    /// formula that becomes empty. False if the item cannot be removed.
    pub(crate) fn detach_last_item(&mut self, item: Ptr) -> bool {
        let Some(previous) = self.node_before(item) else {
            return false;
        };
        let end = self.link(item);
        self.set_link(item, NULL);
        self.set_link(previous, end);
        if end == NULL {
            self.cur_list.tail = previous;
        } else if !self.is_char_node(previous)
            && self.type_(previous) == MATH_NODE
            && self.subtype(previous) == BEGIN_M_CODE
            && let Some(before) = self.node_before(previous)
        {
            self.set_link(before, NULL);
            self.cur_list.tail = before;
            self.flush_node_list(previous);
        }
        true
    }
}

// --- displays ---------------------------------------------------------------------

impl Engine {
    /// The value of `\predisplaydirection` for a display at this place.
    pub(crate) fn direction_before_display(&self) -> i32 {
        let top = self.cur_list.open_segments;
        if top == NULL {
            return 0;
        }
        match self.info(top) {
            MATH_SEGMENT => 0,
            RIGHT_TO_LEFT => -1,
            _ => 1,
        }
    }

    /// The nodes of the last line in the order in which they are visible, seen
    /// from the side where text with the given direction starts.
    pub(crate) fn visible_order(&self, list: Ptr, from_right: bool) -> Vec<Ptr> {
        let mut runs = vec![Run::new(MATH_SEGMENT, false)];
        let mut p = list;
        while p != NULL {
            self.add_to_runs(&mut runs, p);
            p = self.link(p);
        }
        let mut nodes = close_runs(runs);
        if from_right {
            nodes.reverse();
        }
        nodes
    }

    /// Adds node `p` to the innermost run, and starts or ends a run at a math node.
    /// False if the node ends a segment that is not open.
    ///
    /// Formulas run from left to right, so they matter only within right-to-left
    /// text.
    fn add_to_runs(&self, runs: &mut Vec<Run>, p: Ptr) -> bool {
        let mut proper = true;
        let mut opened = None;
        if !self.is_char_node(p)
            && self.type_(p) == MATH_NODE
            && let Some(top) = runs.last()
        {
            let kind = kind_of(self.subtype(p));
            if kind == MATH_SEGMENT && !top.turned {
                // A formula in ordinary text.
            } else if !is_end(self.subtype(p)) {
                opened = Some(Run {
                    turned: top.turned || kind == RIGHT_TO_LEFT,
                    ..Run::new(kind, kind == RIGHT_TO_LEFT)
                });
            } else if runs.len() > 1 && top.kind == kind {
                close_run(runs);
            } else {
                proper = false;
            }
        }
        if let Some(run) = runs.last_mut() {
            run.nodes.push(p);
        }
        runs.extend(opened);
        proper
    }

    /// Keeps the size, the position and the glue at both ends of the line before a
    /// display. A display in text with a direction becomes a similar line.
    pub(crate) fn keep_line_frame(&mut self) {
        let line = self.just_box;
        let frame = self.get_node(BOX_NODE_SIZE);
        self.set_type(frame, HLIST_NODE);
        self.set_subtype(frame, MIN_QUARTERWORD);
        self.set_height(frame, 0);
        self.set_depth(frame, 0);
        self.copy_frame(line, frame);
        let first = self.list_ptr(line);
        // Only the rule that marks an overfull line comes after `\rightskip`.
        let (mut last, mut p) = (first, first);
        while p != NULL {
            if self.is_char_node(p) || self.type_(p) != RULE_NODE {
                last = p;
            }
            p = self.link(p);
        }
        let left = self.edge_glue(first, LEFT_SKIP_CODE);
        let right = self.edge_glue(last, RIGHT_SKIP_CODE);
        self.set_list_ptr(frame, left);
        self.set_link(left, right);
        self.cur_list.display_frame = frame;
    }

    /// A copy of the glue node `p` if it is the glue parameter `code`, else glue
    /// without width.
    fn edge_glue(&mut self, p: Ptr, code: i32) -> Ptr {
        let mut glue = ZERO_GLUE;
        if p != NULL
            && !self.is_char_node(p)
            && self.type_(p) == GLUE_NODE
            && self.subtype(p) == code + 1
        {
            glue = self.glue_ptr(p);
        }
        let q = self.new_glue(glue);
        self.set_subtype(q, code + 1);
        q
    }

    /// Copies width, shift amount and glue setting from box `from` to box `to`.
    fn copy_frame(&mut self, from: Ptr, to: Ptr) {
        self.set_width(to, self.width(from));
        self.set_shift_amount(to, self.shift_amount(from));
        self.set_glue_sign(to, self.glue_sign(from));
        self.set_glue_order(to, self.glue_order(from));
        self.set_glue_set(to, self.glue_set(from));
    }

    /// Forgets the line before a display.
    pub(crate) fn drop_line_frame(&mut self) {
        self.flush_node_list(self.cur_list.display_frame);
        self.cur_list.display_frame = NULL;
    }

    /// Packages the list `p` with a part of a display into a line in which it
    /// starts `d` to the right of `\displayindent`. The line looks like the line of
    /// text before the display, and the glue at its ends is compensated.
    pub(crate) fn frame_display(&mut self, p: Ptr, d: Scaled) -> R<Ptr> {
        let width = self.list_width(p);
        let mut last = p;
        while self.link(last) != NULL {
            last = self.link(last);
        }
        let frame = self.cur_list.display_frame;
        let (line_width, line_shift, left, right) = if frame == NULL {
            (self.display_width(), self.display_indent(), NULL, NULL)
        } else {
            let left = self.list_ptr(frame);
            let shift = self.shift_amount(frame);
            (self.width(frame), shift, left, self.link(left))
        };
        let before = self
            .display_indent()
            .wrapping_add(d)
            .wrapping_sub(line_shift);
        let after = line_width.wrapping_sub(before).wrapping_sub(width);

        let begin = self.new_math(0, BEGIN_M_CODE);
        let gap = self.compensated_gap(left, before);
        self.set_link(begin, gap);
        self.set_link(gap, p);
        let gap = self.compensated_gap(right, after);
        self.set_link(last, gap);
        let end = self.new_math(0, END_M_CODE);
        self.set_link(gap, end);
        let mut list = begin;
        if self.has_edge_glue(left) {
            list = self.new_glue(self.glue_ptr(left));
            self.set_subtype(list, LEFT_SKIP_CODE + 1);
            self.set_link(list, begin);
        }
        if self.has_edge_glue(right) {
            let glue = self.new_glue(self.glue_ptr(right));
            self.set_subtype(glue, RIGHT_SKIP_CODE + 1);
            self.set_link(end, glue);
        }
        let line = self.hpack_natural(list)?;
        if frame == NULL {
            self.set_width(line, line_width);
            self.set_shift_amount(line, line_shift);
        } else {
            self.copy_frame(frame, line);
        }
        Ok(line)
    }

    fn has_edge_glue(&self, p: Ptr) -> bool {
        p != NULL && self.glue_ptr(p) != ZERO_GLUE
    }

    /// Space of the given width next to the glue node `edge`: it takes back width,
    /// stretch and shrink of that glue.
    fn compensated_gap(&mut self, edge: Ptr, width: Scaled) -> Ptr {
        if !self.has_edge_glue(edge) {
            return self.new_kern(width);
        }
        let edge_glue = self.glue_ptr(edge);
        let spec = self.new_spec(edge_glue);
        self.set_width(spec, width.wrapping_sub(self.width(edge_glue)));
        self.set_stretch(spec, self.stretch(edge_glue).wrapping_neg());
        self.set_shrink(spec, self.shrink(edge_glue).wrapping_neg());
        let gap = self.new_glue(spec);
        self.set_glue_ref_count(spec, NULL);
        self.set_subtype(gap, self.subtype(edge));
        gap
    }
}

// --- pages ------------------------------------------------------------------------

impl Engine {
    /// Writes the box `p`, which is a whole page: puts the lists in it into the order
    /// in which they appear from left to right, and reports segments that were not
    /// closed or not opened at the end.
    pub(crate) fn page_out(&mut self, p: Ptr) -> R {
        if !self.config.extended {
            return self.box_out(p);
        }
        self.ship.leader_problems.clear();
        self.ship.problems = self.turn_box(p, false);
        self.box_out(p)?;
        let problems = std::mem::take(&mut self.ship.problems);
        if problems != SegmentProblems::default() {
            self.print_ln();
            self.print_segment_problems(problems);
            self.print_char(i32::from(b')'));
            self.print_ln();
        }
        Ok(())
    }

    /// The first copy of a leader box is on the page. Its problems count now, and only
    /// once; those of a box without a copy never count.
    pub(crate) fn count_leader_problems(&mut self, leader_box: Ptr) {
        let list = &mut self.ship.leader_problems;
        if let Some(k) = list.iter().position(|entry| entry.0 == leader_box) {
            let (_, problems) = list.swap_remove(k);
            self.ship.problems.add(problems);
        }
    }

    fn turn_box(&mut self, this_box: Ptr, right_to_left: bool) -> SegmentProblems {
        if self.type_(this_box) == VLIST_NODE {
            self.turn_vlist(this_box, right_to_left)
        } else {
            // A display is always set from left to right.
            let right_to_left = right_to_left && self.subtype(this_box) != DISPLAY_BOX;
            self.turn_hlist(this_box, right_to_left)
        }
    }

    /// In right-to-left text the boxes in a vertical list are aligned at its right
    /// edge.
    fn turn_vlist(&mut self, this_box: Ptr, right_to_left: bool) -> SegmentProblems {
        let mut problems = SegmentProblems::default();
        if right_to_left {
            self.set_subtype(this_box, RIGHT_VBOX);
        }
        let mut p = self.list_ptr(this_box);
        while p != NULL {
            let mut item = p;
            match self.type_(p) {
                HLIST_NODE | VLIST_NODE => problems.add(self.turn_box(p, right_to_left)),
                GLUE_NODE if self.subtype(p) >= A_LEADERS => {
                    self.turn_leaders(p, right_to_left);
                    item = self.leader_ptr(p);
                }
                _ => {}
            }
            if right_to_left && matches!(self.type_(item), HLIST_NODE | VLIST_NODE) {
                let shift = self
                    .width(this_box)
                    .wrapping_sub(self.width(item))
                    .wrapping_sub(self.shift_amount(item));
                self.set_shift_amount(item, shift);
            }
            p = self.link(p);
        }
        problems
    }

    fn turn_hlist(&mut self, this_box: Ptr, right_to_left: bool) -> SegmentProblems {
        let mut problems = SegmentProblems::default();
        if self.list_ptr(this_box) == NULL {
            return problems;
        }
        if !right_to_left && !self.has_directions(this_box) {
            return self.turn_inner_boxes(this_box);
        }
        let mut runs = vec![Run::new(MATH_SEGMENT, right_to_left)];
        let (mut cur_g, mut cur_glue) = (0, 0.0);
        let mut x: Scaled = 0;
        let mut p = self.list_ptr(this_box);
        while p != NULL {
            let next = self.link(p);
            let reversed = runs.last().is_some_and(|run| run.right_to_left);
            let mut width = 0;
            if self.is_char_node(p) {
                width = self.printed_width(p);
            } else {
                match self.type_(p) {
                    HLIST_NODE | VLIST_NODE => {
                        problems.add(self.turn_box(p, reversed));
                        width = self.width(p);
                    }
                    RULE_NODE | KERN_NODE | MATH_NODE => width = self.width(p),
                    LIGATURE_NODE => width = self.printed_width(self.lig_char(p)),
                    GLUE_NODE => {
                        width = self.fix_glue(this_box, p, &mut cur_glue, &mut cur_g);
                        self.turn_leaders(p, reversed);
                        if reversed || runs.len() > 1 {
                            self.place_leaders(p, x, reversed);
                        }
                    }
                    _ => {}
                }
            }
            x = x.wrapping_add(width);
            if !self.add_to_runs(&mut runs, p) {
                problems.extra += 1;
            }
            p = next;
        }
        problems.missing += runs.len() as i32 - 1;
        let mut nodes = close_runs(runs);
        if right_to_left {
            nodes.reverse();
            let free = self.width(this_box).wrapping_sub(x);
            if free != 0 {
                nodes.insert(0, self.new_kern(free));
            }
        }
        self.set_glue_sign(this_box, NORMAL);
        self.relink(this_box + LIST_OFFSET, &nodes);
        problems
    }

    /// Whether the list of `this_box` contains one of the direction commands.
    pub(crate) fn has_directions(&self, this_box: Ptr) -> bool {
        let mut p = self.list_ptr(this_box);
        while p != NULL {
            if !self.is_char_node(p)
                && self.type_(p) == MATH_NODE
                && kind_of(self.subtype(p)) != MATH_SEGMENT
            {
                return true;
            }
            p = self.link(p);
        }
        false
    }

    /// Prepares the boxes in a horizontal list that has no segments itself.
    fn turn_inner_boxes(&mut self, this_box: Ptr) -> SegmentProblems {
        let mut problems = SegmentProblems::default();
        let mut p = self.list_ptr(this_box);
        while p != NULL {
            if !self.is_char_node(p) {
                match self.type_(p) {
                    HLIST_NODE | VLIST_NODE => problems.add(self.turn_box(p, false)),
                    GLUE_NODE => self.turn_leaders(p, false),
                    _ => {}
                }
            }
            p = self.link(p);
        }
        problems
    }

    /// Links the nodes to a list behind `head`.
    fn relink(&mut self, head: Ptr, nodes: &[Ptr]) {
        let mut tail = head;
        for &p in nodes {
            self.set_link(tail, p);
            tail = p;
        }
        self.set_link(tail, NULL);
    }

    /// Width of the character whose font and character code are stored at `p`.
    fn printed_width(&self, p: Ptr) -> Scaled {
        let f = self.font(p);
        self.char_width(f, self.char_info(f, self.character(p)))
    }

    /// Gives the glue node `p` the width that it has in `this_box`. The rounding
    /// errors are distributed in the order of the text, so this has to happen before
    /// the nodes are moved.
    fn fix_glue(
        &mut self,
        this_box: Ptr,
        p: Ptr,
        cur_glue: &mut f64,
        cur_g: &mut Scaled,
    ) -> Scaled {
        let glue = self.glue_ptr(p);
        let mut width = self.width(glue).wrapping_sub(*cur_g);
        self.advance_glue(this_box, glue, cur_glue, cur_g);
        width = width.wrapping_add(*cur_g);
        let fixed = self.new_spec(glue);
        self.set_width(fixed, width);
        self.set_stretch(fixed, 0);
        self.set_shrink(fixed, 0);
        self.delete_glue_ref(glue);
        self.set_glue_ptr(p, fixed);
        width
    }

    /// Prepares the box of the leaders `p`, if there is one.
    fn turn_leaders(&mut self, p: Ptr, reversed: bool) {
        if self.subtype(p) < A_LEADERS || self.type_(self.leader_ptr(p)) == RULE_NODE {
            return;
        }
        let leader_box = self.leader_ptr(p);
        let problems = self.turn_box(leader_box, reversed);
        if problems != SegmentProblems::default() {
            self.ship.leader_problems.push((leader_box, problems));
        }
    }

    /// Fixes the places of the boxes in the leaders `p` within a segment. The leaders
    /// start at distance `x` from the start of the line. Aligned leaders are aligned
    /// in the order of the text, not in the order on the page.
    fn place_leaders(&mut self, p: Ptr, x: Scaled, reversed: bool) {
        let leader_box = self.leader_ptr(p);
        let subtype = self.subtype(p);
        if subtype < A_LEADERS || self.type_(leader_box) == RULE_NODE {
            return;
        }
        let glue = self.glue_ptr(p);
        let (width, leader_width) = (self.width(glue), self.width(leader_box));
        if leader_width <= 0 || width <= 0 {
            return;
        }
        if reversed {
            let (before, spacing) = right_leaders(subtype, x, width, leader_width);
            self.set_stretch(glue, before);
            self.set_shrink(glue, spacing);
            self.set_subtype(p, RIGHT_LEADERS);
        } else if subtype == A_LEADERS {
            self.set_stretch(glue, x.wrapping_neg().rem_euclid(leader_width));
            self.set_subtype(p, LEFT_LEADERS);
        }
    }
}

/// Distributes boxes of width `leader_width` over right-to-left leaders of the given
/// width that start at `x` (626, 627). Returns the space to the left of the first
/// box and the space between two boxes.
fn right_leaders(subtype: i32, x: Scaled, width: Scaled, leader_width: Scaled) -> (Scaled, Scaled) {
    const ALLOWANCE: i64 = 10; // for rounding errors, as in section 626
    let (x, width, leader_width) = (i64::from(x), i64::from(width), i64::from(leader_width));
    let room = width + ALLOWANCE;
    let mut spacing = 0;
    let before = if subtype == A_LEADERS {
        let to_next = (-x).rem_euclid(leader_width);
        let copies = (room - to_next).max(0) / leader_width;
        if copies == 0 {
            width
        } else {
            width - to_next - copies * leader_width
        }
    } else {
        let copies = room / leader_width;
        let mut free = room % leader_width;
        if subtype == X_LEADERS {
            spacing = free / (copies + 1);
            free -= (copies - 1) * spacing;
        }
        free / 2 - ALLOWANCE
    };
    (before as Scaled, spacing as Scaled)
}

impl Run {
    fn new(kind: i32, right_to_left: bool) -> Run {
        Run {
            kind,
            right_to_left,
            turned: right_to_left,
            nodes: Vec::new(),
        }
    }
}

/// Ends the innermost run and adds its nodes to the run around it.
fn close_run(runs: &mut Vec<Run>) {
    let Some(mut run) = runs.pop() else { return };
    match runs.last_mut() {
        Some(outer) => {
            if run.right_to_left != outer.right_to_left {
                run.nodes.reverse();
            }
            outer.nodes.append(&mut run.nodes);
        }
        None => runs.push(run),
    }
}

/// Ends all runs; returns the nodes in the direction of the outermost one.
fn close_runs(mut runs: Vec<Run>) -> Vec<Ptr> {
    while runs.len() > 1 {
        close_run(&mut runs);
    }
    runs.pop().map(|run| run.nodes).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_leaders_follow_the_text() {
        // Boxes at 3000 and 4000; the leaders start at 2300 and end at 5500.
        assert_eq!(right_leaders(A_LEADERS, 2300, 3200, 1000), (500, 0));
        // No box fits, or the only one is a little too wide.
        assert_eq!(right_leaders(A_LEADERS, 2300, 700, 1000), (700, 0));
        assert_eq!(right_leaders(A_LEADERS, 3000, 995, 1000), (-5, 0));
    }

    #[test]
    fn a_run_is_reversed_if_its_direction_changes() {
        let mut runs = vec![Run::new(MATH_SEGMENT, false)];
        runs[0].nodes.push(1);
        runs.push(Run::new(RIGHT_TO_LEFT, true));
        runs[1].nodes.extend([2, 3]);
        runs.push(Run::new(RIGHT_TO_LEFT, true));
        runs[2].nodes.extend([4, 5]);
        runs.push(Run::new(MATH_SEGMENT, false));
        runs[3].nodes.extend([6, 7]);
        assert_eq!(close_runs(runs), [1, 6, 7, 5, 4, 3, 2]);
    }
}
