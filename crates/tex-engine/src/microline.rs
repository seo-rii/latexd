//! The microtypography of pdfTeX, the part about lines: characters that protrude
//! into the margins (`\pdfprotrudechars`), lines whose fonts are expanded
//! (`\pdfadjustspacing`), and kerns and glue that depend on the characters next to
//! them (`\pdfprependkern`, `\pdfappendkern`, `\pdfadjustinterwordglue`).
//!
//! With the value 1 the first two parameters change only the lines of the result.
//! With a larger value the line breaking algorithm knows about them: it adds the
//! protrusion of both ends to the space that a line has, and it lets the fonts take
//! a part of the difference between a line and its width.

use crate::constants::*;
use crate::extcodes::*;
use crate::micro::per_mille;
use crate::state::*;

/// How much some material can grow and shrink if its fonts are expanded.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FontGive {
    stretch: Scaled,
    shrink: Scaled,
}

impl FontGive {
    fn add(&mut self, other: FontGive) {
        self.stretch = self.stretch.wrapping_add(other.stretch);
        self.shrink = self.shrink.wrapping_add(other.shrink);
    }

    fn sub(&mut self, other: FontGive) {
        self.stretch = self.stretch.wrapping_sub(other.stretch);
        self.shrink = self.shrink.wrapping_sub(other.shrink);
    }
}

/// The result of a search for the character at the end of a line.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Edge {
    /// Nothing was found yet that is visible.
    #[default]
    Open,
    /// There is something else than a character.
    Blocked,
    /// Character number `.1` of font `.0`.
    Char(i32, i32),
    /// The same, but the character is a ligature.
    Ligature(i32, i32),
}

/// The parts of `ParState` for paragraphs whose lines are judged with expansion or
/// protrusion.
#[derive(Debug, Clone, Default)]
pub struct ParMicro {
    /// `\pdfadjustspacing` is larger than 1.
    expands: bool,
    /// `\pdfprotrudechars` is larger than 1.
    protrudes: bool,
    /// Step, stretch limit and shrink limit of the fonts in this paragraph.
    limits: Option<[i32; 3]>,
    /// The sum from the beginning of the paragraph to `cur_p`, or to the end of a
    /// pre-break text at `cur_p`.
    give: FontGive,
    /// The end of the material in front of `cur_p`, and its position in terms of
    /// `passed`.
    end: Edge,
    end_position: i32,
    /// The number of nodes in front of `cur_p`.
    passed: i32,
    /// The value of `give` at the beginning of the lines that start at `cur_p`.
    break_give: FontGive,
    /// What is known about the breakpoint of the passive node with this serial number.
    starts: Vec<LineStart>,
}

/// The beginning of lines: the values of `give` and `passed` there.
#[derive(Debug, Clone, Copy, Default)]
struct LineStart {
    give: FontGive,
    passed: i32,
}

impl ParMicro {
    #[inline(always)]
    pub(crate) fn active(&self) -> bool {
        self.expands || self.protrudes
    }

    /// Gets ready for another pass over the paragraph.
    pub(crate) fn start_pass(&mut self) {
        self.give = FontGive::default();
        self.end = Edge::Open;
        self.end_position = 0;
        self.passed = 0;
        self.starts.clear();
        self.starts.push(LineStart::default());
    }

    /// A passive node for the current breakpoint was made.
    #[inline(always)]
    pub(crate) fn keep_break(&mut self) {
        if self.active() {
            self.starts.push(LineStart {
                give: self.break_give,
                passed: self.passed,
            });
        }
    }
}

impl Engine {
    // --- how much fonts can give --------------------------------------------------

    /// What character `c` of font `f` contributes to the give of a line.
    fn char_give(&self, f: i32, c: i32) -> FontGive {
        let Some(micro) = &self.fnt(f).micro else {
            return FontGive::default();
        };
        if micro.step == 0 {
            return FontGive::default();
        }
        let factor = self.font_code(EF_CODE_BASE, f, c);
        let width = self.char_width(f, self.char_info(f, c));
        let change = |limit_font: i32| {
            let font = self.fnt(limit_font);
            if limit_font == NULL_FONT || c < font.bc || c > font.ec {
                return 0;
            }
            self.char_width(limit_font, self.char_info(limit_font, c)) - width
        };
        FontGive {
            stretch: per_mille(change(micro.stretch_font), factor),
            shrink: per_mille(-change(micro.shrink_font), factor),
        }
    }

    /// The word with the font and the number of the character in node `p`.
    fn character_word(&self, p: Ptr) -> Option<Word> {
        if p == NULL {
            None
        } else if self.is_char_node(p) {
            Some(self.mem.get(p))
        } else if self.type_(p) == LIGATURE_NODE {
            Some(self.mem.get(self.lig_char(p)))
        } else {
            None
        }
    }

    /// The kern that the lig/kern program of font `f` puts between two characters.
    fn kern_between(&self, f: i32, left: i32, right: i32) -> Scaled {
        let font = self.fnt(f);
        if left < font.bc || left > font.ec {
            return 0;
        }
        let i = self.char_info(f, left);
        if self.char_tag(i) != LIG_TAG {
            return 0;
        }
        let mut k = self.lig_kern_start(f, i);
        let mut step = self.font_info.get(k);
        if step.b0() > STOP_FLAG {
            k = self.lig_kern_restart(f, step);
            step = self.font_info.get(k);
        }
        loop {
            if step.b1() == right && step.b0() <= STOP_FLAG {
                return if step.b2() >= KERN_FLAG {
                    self.char_kern(f, step)
                } else {
                    0
                };
            }
            if step.b0() >= STOP_FLAG {
                return 0;
            }
            k += step.b0() + 1;
            step = self.font_info.get(k);
        }
    }

    /// What the kern node `p` contributes: a kern from the metrics between two
    /// characters would be another one in an expanded font. In the final line,
    /// however, it keeps its width.
    fn kern_give(&self, prev: Ptr, p: Ptr) -> FontGive {
        let none = FontGive::default();
        if self.subtype(p) != NORMAL {
            return none;
        }
        let (Some(left), Some(right)) =
            (self.character_word(prev), self.character_word(self.link(p)))
        else {
            return none;
        };
        let (f, l, r) = (left.b0(), left.b1(), right.b1());
        let Some(micro) = &self.fnt(f).micro else {
            return none;
        };
        if micro.step == 0 || right.b0() != f {
            return none;
        }
        let factor = self.font_code(EF_CODE_BASE, f, l);
        let change = |limit_font: i32| {
            if limit_font == NULL_FONT {
                return 0;
            }
            self.kern_between(limit_font, l, r) - self.width(p)
        };
        FontGive {
            stretch: per_mille(change(micro.stretch_font), factor),
            shrink: per_mille(-change(micro.shrink_font), factor),
        }
    }

    /// The give of node `p` of a horizontal list; `prev` is the node before it.
    fn node_give(&self, prev: Ptr, p: Ptr) -> FontGive {
        if let Some(word) = self.character_word(p) {
            self.char_give(word.b0(), word.b1())
        } else if self.type_(p) == KERN_NODE {
            self.kern_give(prev, p)
        } else {
            FontGive::default()
        }
    }

    /// The give of the list that starts at `p`, but at most of `count` nodes.
    fn list_give(&self, mut p: Ptr, mut count: i32) -> FontGive {
        let mut give = FontGive::default();
        let mut prev = NULL;
        while p != NULL && count > 0 {
            give.add(self.node_give(prev, p));
            prev = p;
            p = self.link(p);
            count -= 1;
        }
        give
    }

    // --- characters at the ends of a line -----------------------------------------

    /// Goes on with the search for the character at the edge of a line. `edge` is
    /// the result for the nodes on one side of `p`; the visible content of `p` is
    /// taken instead if `last` is set, otherwise only if there is none yet.
    fn edge_after(&self, edge: Edge, p: Ptr, last: bool) -> Edge {
        if !last && edge != Edge::Open {
            return edge;
        }
        if self.character_word(p).is_some() {
            return self.edge_of_node(p);
        }
        let visible = match self.type_(p) {
            HLIST_NODE if self.list_ptr(p) != NULL => {
                return self.edge_of_list(edge, self.list_ptr(p), last);
            }
            HLIST_NODE => self.width(p) != 0 || self.height(p) != 0 || self.depth(p) != 0,
            WHATSIT_NODE | PENALTY_NODE | INS_NODE | MARK_NODE | ADJUST_NODE => false,
            GLUE_NODE => self.glue_ptr(p) != ZERO_GLUE,
            // Kerns that belong to characters do not hide them.
            KERN_NODE => self.width(p) != 0 && !matches!(self.subtype(p), NORMAL | AUTO_KERN),
            MATH_NODE => self.width(p) != 0,
            DISC_NODE => !self.is_empty_disc(p),
            _ => true,
        };
        if visible { Edge::Blocked } else { edge }
    }

    /// Whether `p`, which is not a character, allows a break without any text.
    fn is_empty_disc(&self, p: Ptr) -> bool {
        self.type_(p) == DISC_NODE
            && self.pre_break(p) == NULL
            && self.post_break(p) == NULL
            && self.replace_count(p) == 0
    }

    fn edge_of_list(&self, mut edge: Edge, mut p: Ptr, last: bool) -> Edge {
        while p != NULL {
            edge = self.edge_after(edge, p, last);
            if !last && edge != Edge::Open {
                break;
            }
            p = self.link(p);
        }
        edge
    }

    /// The edge of a line if `p` is certain to be the node at that place because it
    /// comes from a discretionary. A box is not a character then.
    fn edge_of_node(&self, p: Ptr) -> Edge {
        match self.character_word(p) {
            Some(word) if self.is_char_node(p) => Edge::Char(word.b0(), word.b1()),
            Some(word) => Edge::Ligature(word.b0(), word.b1()),
            None => Edge::Blocked,
        }
    }

    /// How far the character at an edge goes into the margin.
    fn protrusion(&self, table: i32, edge: Edge) -> Scaled {
        match edge {
            Edge::Char(f, c) | Edge::Ligature(f, c) => self.font_code_width(table, f, c),
            _ => 0,
        }
    }

    /// What pdfTeX adds to the give of a line because of the character at an edge:
    /// nothing if it is a normal one, but for a ligature it takes the left
    /// protrusion away from the limits of its font, at both edges. This may well be
    /// an error, but the breakpoints depend on it.
    fn edge_give(&self, edge: Edge) -> FontGive {
        let mut give = FontGive::default();
        let Edge::Ligature(f, c) = edge else {
            return give;
        };
        let Some(micro) = &self.fnt(f).micro else {
            return give;
        };
        if self.font_code(EF_CODE_BASE, f, c) != 0 {
            let width = self.protrusion(LP_CODE_BASE, edge);
            if micro.stretch != 0 {
                give.stretch = -width;
            }
            if micro.shrink != 0 {
                give.shrink = width;
            }
        }
        give
    }

    // --- line breaking --------------------------------------------------------------

    /// Reads the parameters at the beginning of a paragraph.
    pub(crate) fn start_par_micro(&mut self) {
        let extended = self.config.extended;
        self.par.micro.expands = extended && self.pdf_adjust_spacing() > 1;
        self.par.micro.protrudes = extended && self.pdf_protrude_chars() > 1;
        self.par.micro.limits = None;
    }

    /// Makes sure that all expandable fonts of a paragraph have the same limits;
    /// `font_shortfall` depends on them.
    fn check_expansion_limits(&mut self, f: i32) -> R {
        let Some(micro) = &self.fnt(f).micro else {
            return Ok(());
        };
        if micro.step == 0 {
            return Ok(());
        }
        let limits = [micro.step, micro.stretch, micro.shrink];
        match self.par.micro.limits {
            None => {
                self.par.micro.limits = Some(limits);
                Ok(())
            }
            Some(others) if others == limits => Ok(()),
            Some([step, ..]) => {
                let what = if step == limits[0] { "limit" } else { "step" };
                self.fatal_pdf_error(
                    "font expansion",
                    &format!(
                        "using fonts with different {what} of expansion \
                         in one paragraph is not allowed"
                    ),
                )
            }
        }
    }

    /// Notes node `p` of the paragraph, which comes after `prev`.
    pub(crate) fn pass_node(&mut self, prev: Ptr, p: Ptr) -> R {
        if self.par.micro.expands {
            if let Some(word) = self.character_word(p) {
                self.check_expansion_limits(word.b0())?;
            }
            let give = self.node_give(prev, p);
            self.par.micro.give.add(give);
        }
        if self.par.micro.protrudes {
            self.par.micro.passed += 1;
            // A character replaces every other one before it.
            let end = self.edge_after(Edge::Open, p, true);
            if end != Edge::Open {
                self.par.micro.end = end;
                self.par.micro.end_position = self.par.micro.passed;
            }
        }
        Ok(())
    }

    /// Notes the character nodes from `p` to the one before `end`, and returns the
    /// last one.
    pub(crate) fn pass_character_nodes(&mut self, mut p: Ptr, end: Ptr) -> R<Ptr> {
        let mut last = p;
        while p != end {
            self.pass_node(NULL, p)?;
            last = p;
            p = self.link(p);
        }
        Ok(last)
    }

    /// Notes `count` nodes that start at `p`.
    pub(crate) fn pass_nodes(&mut self, mut p: Ptr, mut count: i32) -> R {
        let mut prev = NULL;
        while p != NULL && count > 0 {
            self.pass_node(prev, p)?;
            prev = p;
            p = self.link(p);
            count -= 1;
        }
        Ok(())
    }

    /// Calls `try_break` for a discretionary with the pre-break text `text`.
    pub(crate) fn try_break_after(&mut self, text: Ptr, penalty: i32) -> R {
        if !self.par.micro.active() {
            return self.try_break(penalty, HYPHENATED);
        }
        let micro = &self.par.micro;
        let (give, end, position) = (micro.give, micro.end, micro.end_position);
        self.pass_nodes(text, MAX_HALFWORD)?;
        if text != NULL {
            let mut last = text;
            while self.link(last) != NULL {
                last = self.link(last);
            }
            self.par.micro.end = self.edge_of_node(last);
            self.par.micro.end_position = MAX_HALFWORD;
        }
        self.try_break(penalty, HYPHENATED)?;
        self.par.micro.give = give;
        self.par.micro.end = end;
        self.par.micro.end_position = position;
        Ok(())
    }

    /// The counterpart of `compute_break_width`.
    pub(crate) fn compute_break_give(&mut self, break_type: i32) {
        if !self.par.micro.expands {
            return;
        }
        let cur_p = self.par.cur_p;
        let mut give = self.par.micro.give;
        if break_type > UNHYPHENATED && cur_p != NULL {
            give.sub(self.list_give(self.pre_break(cur_p), MAX_HALFWORD));
            give.add(self.list_give(self.link(cur_p), self.replace_count(cur_p)));
            give.sub(self.list_give(self.post_break(cur_p), MAX_HALFWORD));
        }
        self.par.micro.break_give = give;
    }

    /// The difference between the width of a line and its material that is left for
    /// the glue. The line goes from the active node `r` to `cur_p`; `shortfall` is
    /// the whole difference.
    pub(crate) fn micro_shortfall(&mut self, r: Ptr, mut shortfall: Scaled) -> R<Scaled> {
        let passive = self.break_node(r);
        let serial = if passive == NULL {
            0
        } else {
            self.serial(passive)
        };
        let start = self.par.micro.starts[serial as usize];
        let mut give = self.par.micro.give;
        give.sub(start.give);
        if self.par.micro.protrudes {
            let left = self.line_start_edge(passive);
            shortfall = shortfall.wrapping_add(self.protrusion(LP_CODE_BASE, left));
            give.add(self.edge_give(left));
            let right = if self.par.micro.end_position > start.passed {
                self.par.micro.end
            } else {
                Edge::Open
            };
            shortfall = shortfall.wrapping_add(self.protrusion(RP_CODE_BASE, right));
            give.add(self.edge_give(right));
            if self.par.micro.expands {
                self.load_edge_instances(left)?;
                self.load_edge_instances(right)?;
            }
        }
        if !self.par.micro.expands {
            return Ok(shortfall);
        }
        let Some([step, stretch, shrink]) = self.par.micro.limits else {
            return Ok(shortfall);
        };
        Ok(if shortfall > 0 {
            font_shortfall(shortfall, give.stretch, stretch / step)
        } else if shortfall < 0 {
            -font_shortfall(-shortfall, give.shrink, shrink / step)
        } else {
            0
        })
    }

    /// Finds the character at the beginning of the lines that start at a break. The
    /// first node of the paragraph is treated as if there was a break at it, too.
    fn line_start_edge(&self, passive: Ptr) -> Edge {
        let mut p = if passive == NULL {
            self.link(TEMP_HEAD)
        } else {
            self.cur_break(passive)
        };
        if !self.is_char_node(p) && self.type_(p) == DISC_NODE {
            if self.post_break(p) != NULL {
                return self.edge_of_node(self.post_break(p));
            }
            for _ in 0..=self.replace_count(p) {
                p = self.link(p);
            }
        }
        // 879: what disappears after the break
        while p != NULL && !self.is_char_node(p) && !self.non_discardable(p) {
            if self.type_(p) == KERN_NODE && self.subtype(p) != EXPLICIT {
                break;
            }
            p = self.link(p);
        }
        self.edge_of_list(Edge::Open, p, false)
    }

    // --- the finished lines ---------------------------------------------------------

    /// Makes the box for a line, with margin kerns and expanded fonts. `list` ends
    /// with the `\rightskip` glue and starts with the `\leftskip` glue, if that is not
    /// zero. The line was broken at the node `at`, which is `NULL` at the end of the
    /// paragraph.
    pub(crate) fn pack_line(&mut self, mut list: Ptr, width: Scaled, at: Ptr) -> R<Ptr> {
        if self.pdf_protrude_chars() > 0 {
            list = self.add_margin_kerns(list, at)?;
        }
        if self.pdf_adjust_spacing() > 0
            && let Some(share) = self.needed_expansion(list, width)
        {
            if share == 0 {
                // The line is almost right. The glue stays as it is, too.
                let line = self.hpack(list, 0, ADDITIONAL)?;
                self.set_width(line, width);
                return Ok(line);
            }
            self.expand_list(list, share)?;
        }
        self.hpack(list, width, EXACTLY)
    }

    /// Whether `p` is a kern for protrusion. Such a kern belongs to its line and
    /// disappears if the line is unpacked.
    pub(crate) fn is_margin_kern(&self, p: Ptr) -> bool {
        !self.is_char_node(p) && self.type_(p) == KERN_NODE && self.subtype(p) == MARGIN_KERN_NODE
    }

    /// Whether the margin kern `p` is the one at the end of its line. The width word
    /// has room for this.
    pub(crate) fn is_right_margin_kern(&self, p: Ptr) -> bool {
        self.mem.get(p + WIDTH_OFFSET).rh() != 0
    }

    /// The kern for the character at one edge of a line, or `NULL` if the character
    /// does not protrude. `table` is the table with its code.
    fn new_margin_kern(&mut self, table: i32, edge: Edge) -> Ptr {
        let width = self.protrusion(table, edge);
        if width == 0 {
            return NULL;
        }
        let kern = self.new_kern(0);
        self.set_subtype(kern, MARGIN_KERN_NODE);
        let is_right = i32::from(table == RP_CODE_BASE);
        self.mem
            .set(kern + WIDTH_OFFSET, Word::hh(is_right, -width));
        kern
    }

    fn add_margin_kerns(&mut self, list: Ptr, at: Ptr) -> R<Ptr> {
        // The kerns are between the glue at both ends and the material.
        let left_skip = if self.left_skip() == ZERO_GLUE {
            NULL
        } else {
            list
        };
        let first = if left_skip == NULL {
            list
        } else {
            self.link(list)
        };
        let start = self.edge_of_list(Edge::Open, first, false);
        let (end, last) = self.end_of_line(first, at);
        if self.pdf_adjust_spacing() > 0 {
            for (table, edge) in [(LP_CODE_BASE, start), (RP_CODE_BASE, end)] {
                if self.protrusion(table, edge) != 0 {
                    self.load_edge_instances(edge)?;
                }
            }
        }

        let kern = self.new_margin_kern(RP_CODE_BASE, end);
        if kern != NULL && last != NULL {
            self.set_link(kern, self.link(last));
            self.set_link(last, kern);
        }
        let kern = self.new_margin_kern(LP_CODE_BASE, start);
        if kern == NULL {
            return Ok(list);
        }
        self.set_link(kern, first);
        if left_skip == NULL {
            return Ok(kern);
        }
        self.set_link(left_skip, kern);
        Ok(list)
    }

    /// Finds the character at the end of a line, and the node after which a kern for
    /// it belongs. The line starts at `first` and was broken at the node `at`.
    fn end_of_line(&self, first: Ptr, at: Ptr) -> (Edge, Ptr) {
        let mut stop = at;
        if at == NULL {
            // The last nodes are `\parfillskip` and `\rightskip`.
            stop = first;
            while self.link(self.link(stop)) != NULL {
                stop = self.link(stop);
            }
        } else if self.type_(at) == DISC_NODE {
            // The pre-break text is between the discretionary and `\rightskip`.
            let mut last = at;
            while self.link(self.link(last)) != NULL {
                last = self.link(last);
            }
            if last != at {
                return (self.edge_of_node(last), last);
            }
        }
        let (mut edge, mut last) = (Edge::Open, NULL);
        let mut p = first;
        while p != stop {
            edge = self.edge_after(edge, p, true);
            last = p;
            p = self.link(p);
        }
        (edge, last)
    }

    /// How much the fonts of a line have to be expanded, so that the glue has less to
    /// do: a part of their limits in thousandths, negative if the line is too wide.
    fn needed_expansion(&self, list: Ptr, width: Scaled) -> Option<i32> {
        let mut natural = 0_i32;
        let mut stretch = [0_i32; 4];
        let mut give = FontGive::default();
        let (mut prev, mut p) = (NULL, list);
        while p != NULL {
            give.add(self.node_give(prev, p));
            natural = natural.wrapping_add(match self.character_word(p) {
                Some(word) => self.char_width(word.b0(), self.char_info(word.b0(), word.b1())),
                None => match self.type_(p) {
                    HLIST_NODE | VLIST_NODE | RULE_NODE | UNSET_NODE | KERN_NODE | MATH_NODE => {
                        self.width(p)
                    }
                    GLUE_NODE => {
                        let g = self.glue_ptr(p);
                        let order = self.stretch_order(g) as usize;
                        stretch[order] = stretch[order].wrapping_add(self.stretch(g));
                        self.width(g)
                    }
                    _ => 0,
                },
            });
            prev = p;
            p = self.link(p);
        }
        let difference = width.wrapping_sub(natural);
        let is_filled = stretch[1..].iter().any(|&s| s != 0);
        let (sign, available) = if difference > 0 {
            (1, if is_filled { 0 } else { give.stretch })
        } else {
            (-1, give.shrink)
        };
        if difference == 0 || available <= 0 {
            return None;
        }
        Some(sign * expansion_share(difference.wrapping_abs(), available))
    }

    /// Expands the characters of a list. `share` is the part of the limit to use, in
    /// thousandths; it is negative if the fonts shrink.
    fn expand_list(&mut self, mut p: Ptr, share: i32) -> R {
        while p != NULL {
            if self.is_char_node(p) {
                self.expand_character(p, share)?;
            } else if self.type_(p) == LIGATURE_NODE {
                self.expand_character(self.lig_char(p), share)?;
                let k = self.font(self.lig_char(p));
                let mut q = self.lig_ptr(p);
                while q != NULL {
                    self.set_font(q, k);
                    q = self.link(q);
                }
            } else if self.type_(p) == DISC_NODE {
                self.expand_list(self.pre_break(p), share)?;
                self.expand_list(self.post_break(p), share)?;
            }
            p = self.link(p);
        }
        Ok(())
    }

    /// Replaces the font in the character word `p`.
    fn expand_character(&mut self, p: Ptr, share: i32) -> R {
        let (f, c) = (self.font(p), self.character(p));
        let k = self.character_instance(f, c, share)?;
        self.set_font(p, k);
        Ok(())
    }

    /// The instance of font `f` for character `c` if `share` thousandths of the limit
    /// are used.
    fn character_instance(&mut self, f: i32, c: i32, share: i32) -> R<i32> {
        let Some(micro) = &self.fnt(f).micro else {
            return Ok(f);
        };
        if micro.step == 0 {
            return Ok(f);
        }
        let limit = if share > 0 {
            micro.stretch
        } else {
            micro.shrink
        };
        let factor = self.font_code(EF_CODE_BASE, f, c);
        let ratio = expansion_ratio(share.abs(), limit, factor, micro.step);
        let k = self.expanded_font(f, share.signum() * ratio)?;
        if k == NULL_FONT {
            self.fatal_pdf_error("font expansion", "uninitialized pdf_font_elink")?;
        }
        Ok(k)
    }

    /// pdfTeX loads both limits of the font for a character that protrudes. This has
    /// an effect on the numbers of the fonts.
    fn load_edge_instances(&mut self, edge: Edge) -> R {
        if let Edge::Char(f, c) | Edge::Ligature(f, c) = edge
            && self.font_code(EF_CODE_BASE, f, c) != 1000
        {
            self.character_instance(f, c, 1000)?;
            self.character_instance(f, c, -1000)?;
        }
        Ok(())
    }

    /// The parameters for the dimensions of lines are "not set" at first.
    pub(crate) fn set_initial_line_dimensions(&mut self) {
        for code in [
            PDF_FIRST_LINE_HEIGHT_CODE,
            PDF_LAST_LINE_DEPTH_CODE,
            PDF_EACH_LINE_HEIGHT_CODE,
            PDF_EACH_LINE_DEPTH_CODE,
            PDF_IGNORED_DIMEN_CODE,
        ] {
            self.set_equiv(DIMEN_BASE + code, IGNORE_DEPTH);
        }
    }

    /// Sets the height and depth of the line `just_box` to the values of
    /// `\pdfeachlineheight` and its relatives.
    pub(crate) fn set_line_dimensions(&mut self, is_first: bool, is_last: bool) {
        let ignored = self.pdf_ignored_dimen();
        let given = |value: Scaled| (value != ignored).then_some(value);
        let mut height = given(self.pdf_each_line_height());
        let mut depth = given(self.pdf_each_line_depth());
        if is_first {
            height = given(self.pdf_first_line_height()).or(height);
        }
        if is_last {
            depth = given(self.pdf_last_line_depth()).or(depth);
        }
        if let Some(height) = height {
            self.set_height(self.just_box, height);
        }
        if let Some(depth) = depth {
            self.set_depth(self.just_box, depth);
        }
    }

    // --- kerns and glue next to characters --------------------------------------------

    /// Whether characters get kerns from `\knbccode` and `\knaccode`.
    pub(crate) fn has_auto_kerns(&self) -> bool {
        self.config.extended && (self.pdf_prepend_kern() > 0 || self.pdf_append_kern() > 0)
    }

    /// The width of the kern between two characters of font `f`. One of them is
    /// `NON_CHAR` at the beginning and at the end of a string of characters.
    pub(crate) fn auto_kern_width(&self, f: i32, left: i32, right: i32) -> Scaled {
        let mut width = 0;
        if left < NON_CHAR && self.pdf_append_kern() > 0 {
            width += self.font_code_width(KN_AC_CODE_BASE, f, left);
        }
        if right < NON_CHAR && self.pdf_prepend_kern() > 0 {
            width += self.font_code_width(KN_BC_CODE_BASE, f, right);
        }
        width
    }

    /// A kern node with this width, or `NULL` if it would not do anything.
    pub(crate) fn new_auto_kern(&mut self, width: Scaled) -> Ptr {
        if width == 0 {
            return NULL;
        }
        let kern = self.new_kern(width);
        self.set_subtype(kern, AUTO_KERN);
        kern
    }

    /// The hyphen `q` of a `\-` with the kerns around it.
    pub(crate) fn kern_around(&mut self, f: i32, q: Ptr) -> Ptr {
        if q == NULL || !self.has_auto_kerns() {
            return q;
        }
        let c = self.character(q);
        let after = self.new_auto_kern(self.auto_kern_width(f, c, NON_CHAR));
        self.set_link(q, after);
        let before = self.new_auto_kern(self.auto_kern_width(f, NON_CHAR, c));
        if before == NULL {
            return q;
        }
        self.set_link(before, q);
        before
    }

    /// `\pdfadjustinterwordglue` is positive, so the glue between words depends on
    /// the character in front of it and not on the space factor.
    pub(crate) fn adjusts_interword_glue(&self) -> bool {
        self.config.extended && self.pdf_adjust_interword_glue() > 0
    }

    /// Changes the glue node `p`, which comes after the tail of the current list.
    pub(crate) fn adjust_interword_glue(&mut self, p: Ptr) {
        let Some(word) = self.character_word(self.last_visible_tail()) else {
            return;
        };
        let (f, c) = (word.b0(), word.b1());
        let width = self.font_code_width(KN_BS_CODE_BASE, f, c);
        let stretch = self.font_code_width(ST_BS_CODE_BASE, f, c);
        let shrink = self.font_code_width(SH_BS_CODE_BASE, f, c);
        if width == 0 && stretch == 0 && shrink == 0 {
            return;
        }
        let old = self.glue_ptr(p);
        let new = self.new_spec(old);
        self.set_width(new, self.width(new).wrapping_add(width));
        self.set_stretch(new, self.stretch(new).wrapping_add(stretch));
        self.set_shrink(new, self.shrink(new).wrapping_add(shrink));
        self.delete_glue_ref(old);
        self.set_glue_ptr(p, new);
    }

    /// The tail of the current list, or the node in front of it if the tail is the
    /// kern after a character.
    fn last_visible_tail(&self) -> Ptr {
        let tail = self.cur_list.tail;
        if tail == self.cur_list.head {
            return NULL;
        }
        if self.is_char_node(tail)
            || self.type_(tail) != KERN_NODE
            || self.subtype(tail) != AUTO_KERN
        {
            return tail;
        }
        self.before_tail()
    }

    /// The node in front of the tail, which can also be a part of the replaced text of
    /// a discretionary.
    fn before_tail(&self) -> Ptr {
        let tail = self.cur_list.tail;
        let mut p = self.cur_list.head;
        while p != tail && self.link(p) != tail {
            p = self.link(p);
        }
        p
    }

    /// Adds the kern in front of the character `c`, which starts a string. An empty
    /// discretionary at the tail of the list comes after the kern.
    pub(crate) fn start_with_auto_kern(&mut self, f: i32, c: i32) {
        let kern = self.new_auto_kern(self.auto_kern_width(f, NON_CHAR, c));
        if kern == NULL {
            return;
        }
        let tail = self.cur_list.tail;
        if tail != self.cur_list.head && !self.is_char_node(tail) && self.is_empty_disc(tail) {
            let before = self.before_tail();
            self.set_link(before, kern);
            self.set_link(kern, tail);
        } else {
            self.tail_append(kern);
        }
    }
}

/// What remains of a difference if the fonts can give up to `give` in `steps`
/// steps. If they can take all of it, the remainder is estimated as half a step.
fn font_shortfall(difference: Scaled, give: Scaled, steps: i32) -> Scaled {
    if give > difference && steps > 0 {
        give / steps / 2
    } else {
        difference.wrapping_sub(give.max(0))
    }
}

/// The part of the available expansion that a line needs, in thousandths.
fn expansion_share(difference: Scaled, available: Scaled) -> i32 {
    if difference >= available {
        return 1000;
    }
    let (difference, available) = (i64::from(difference), i64::from(available));
    ((2000 * difference + available) / (2 * available)) as i32
}

/// The expansion of a character: a multiple of the step close to `share` of its
/// limit, which `\efcode` makes smaller.
fn expansion_ratio(share: i32, limit: i32, factor: i32, step: i32) -> i32 {
    let exact = i64::from(share) * i64::from(limit) * i64::from(factor);
    let ratio = ((exact + 500_000) / 1_000_000) as i32;
    let rest = ratio % step;
    if 2 * rest >= step {
        ratio - rest + step
    } else {
        ratio - rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fonts_take_a_part_of_the_difference() {
        // Not enough: the rest is left for the glue.
        assert_eq!(font_shortfall(5000, 2000, 4), 3000);
        assert_eq!(font_shortfall(5000, 5000, 4), 0);
        // Enough: half a step may be left.
        assert_eq!(font_shortfall(5000, 8000, 4), 1000);
        // Protruding ligatures can make the give negative.
        assert_eq!(font_shortfall(5000, -2000, 4), 5000);
    }

    #[test]
    fn expansion_is_a_multiple_of_the_step() {
        assert_eq!(expansion_share(100, 300), 333);
        assert_eq!(expansion_share(200, 300), 667);
        assert_eq!(expansion_share(400, 300), 1000);
        assert_eq!(expansion_share(400, 0), 1000);

        assert_eq!(expansion_ratio(1000, 20, 1000, 1), 20);
        assert_eq!(expansion_ratio(333, 20, 1000, 1), 7);
        assert_eq!(expansion_ratio(333, 20, 500, 1), 3);
        assert_eq!(expansion_ratio(333, 20, 1000, 5), 5);
        assert_eq!(expansion_ratio(400, 20, 1000, 5), 10);
        assert_eq!(expansion_ratio(1000, 20, 0, 5), 0);
    }
}
