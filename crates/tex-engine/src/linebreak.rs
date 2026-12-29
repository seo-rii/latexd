//! Breaking a paragraph into lines (parts 38 and 39).
//!
//! `line_break` takes the horizontal list of a finished paragraph, looks for the
//! sequence of breakpoints with the fewest demerits, and appends the resulting
//! lines to the enclosing vertical list. Sums of dimensions wrap around on
//! overflow, as they do in the original program.

use crate::constants::*;
use crate::etexnodes::LastLineFit;
use crate::lines::Line;
use crate::microline::ParMicro;
use crate::state::*;
use crate::texxet::formula_boundary;

/// Natural width (1), stretch per order of infinity (2 to 5) and shrink (6) of
/// some material (823). Index 0 is unused.
type Widths = [Scaled; 7];

/// Variables of parts 38 and 39 (sections 821 to 872).
#[derive(Debug, Clone, Default)]
pub struct ParState {
    // 821
    /// Most recent node of the passive list.
    pub passive: Ptr,
    /// Most recent node that was printed.
    pub printed_node: Ptr,
    /// Number of passive nodes made in this pass.
    pub pass_number: i32,
    // 823
    /// Distance from the first active node to `cur_p`.
    pub active_width: Widths,
    /// Length of an empty line.
    pub background: Widths,
    /// Length computed after the current break.
    pub break_width: Widths,
    // 825
    pub no_shrink_error_yet: bool,
    // 828
    /// The breakpoint under consideration.
    pub cur_p: Ptr,
    pub second_pass: bool,
    pub final_pass: bool,
    /// Largest badness of a feasible line.
    pub threshold: i32,
    // 833: index is the fitness class
    pub minimal_demerits: [i32; 4],
    pub minimum_demerits: i32,
    pub best_place: [Ptr; 4],
    pub best_pl_line: [i32; 4],
    // 839
    /// Width of the discretionary material in front of a break.
    pub disc_width: Scaled,
    // 847
    pub easy_line: i32,
    pub last_special_line: i32,
    pub first_width: Scaled,
    pub second_width: Scaled,
    pub first_indent: Scaled,
    pub second_indent: Scaled,
    // 872
    pub best_bet: Ptr,
    pub fewest_demerits: i32,
    pub best_line: i32,
    pub actual_looseness: i32,
    pub line_diff: i32,
    /// `\lastlinefit` in this paragraph.
    pub fit: LastLineFit,
    /// Expansion and protrusion in this paragraph.
    pub micro: ParMicro,
}

impl Engine {
    /// 826: recovers from infinite shrinkage.
    pub fn finite_shrink(&mut self, p: i32) -> R<i32> {
        if self.par.no_shrink_error_yet {
            self.par.no_shrink_error_yet = false;
            if self.tracing_paragraphs() > 0 {
                self.end_diagnostic(true);
            }
            self.print_err("Infinite glue shrinkage found in a paragraph");
            self.help(&[
                "The paragraph just ended includes some glue that has",
                "infinite shrinkability, e.g., `\\hskip 0pt minus 1fil'.",
                "Such glue doesn't belong there---it allows a paragraph",
                "of any length to fit on one line. But it's safe to proceed,",
                "since the offensive shrinkability has been made finite.",
            ]);
            self.error()?;
            if self.tracing_paragraphs() > 0 {
                self.begin_diagnostic();
            }
        }
        let q = self.new_spec(p);
        self.set_shrink_order(q, NORMAL);
        self.delete_glue_ref(p);
        Ok(q)
    }

    /// 825: `check_shrinkage`. Returns the glue specification to use instead of `p`.
    #[inline]
    fn check_shrinkage(&mut self, p: Ptr) -> R<Ptr> {
        if self.shrink_order(p) != NORMAL && self.shrink(p) != 0 {
            self.finite_shrink(p)
        } else {
            Ok(p)
        }
    }

    /// Width of the character stored in the word at `p`: a character node, or
    /// `lig_char` of a ligature node.
    #[inline(always)]
    fn char_word_width(&self, p: Ptr) -> Scaled {
        let word = self.mem.get(p);
        let f = word.b0();
        self.char_width(f, self.char_info(f, word.b1()))
    }

    /// 841, 842, 870, 871: width of a node in a discretionary or replacement text.
    fn disc_item_width(&mut self, p: Ptr, place: &str) -> R<Scaled> {
        if self.is_char_node(p) {
            return Ok(self.char_word_width(p));
        }
        match self.type_(p) {
            LIGATURE_NODE => Ok(self.char_word_width(self.lig_char(p))),
            #[cfg(feature = "opentype")]
            WHATSIT_NODE if self.subtype(p) == crate::nativeword::NATIVE_WORD => Ok(self.width(p)),
            HLIST_NODE | VLIST_NODE | RULE_NODE | KERN_NODE => Ok(self.width(p)),
            _ => self.confusion(place),
        }
    }

    // --- the active list ------------------------------------------------------

    /// 832, 861: adds the delta node `r` to `widths`.
    #[inline(always)]
    fn update_width(&self, widths: &mut Widths, r: Ptr) {
        let node = &self.mem.as_slice()[r as usize..r as usize + 7];
        for k in 1..7 {
            widths[k] = widths[k].wrapping_add(node[k].int());
        }
    }

    /// 843, 844: puts a delta node with the difference `to - from` between `prev_r` and `r`.
    fn insert_delta(&mut self, prev_r: Ptr, r: Ptr, from: &Widths, to: &Widths) -> Ptr {
        let q = self.get_node(DELTA_NODE_SIZE);
        self.set_link(q, r);
        self.set_type(q, DELTA_NODE);
        self.set_subtype(q, 0);
        for k in 1..7 {
            self.set_mem_sc(q + k as i32, to[k].wrapping_sub(from[k]));
        }
        self.set_link(prev_r, q);
        q
    }

    /// 837
    fn compute_break_width(&mut self, break_type: i32) -> R {
        self.par.break_width = self.par.background;
        let cur_p = self.par.cur_p;
        let mut s = cur_p;
        if break_type > UNHYPHENATED && cur_p != NULL {
            // 840
            let mut t = self.replace_count(cur_p);
            let mut v = cur_p;
            s = self.post_break(cur_p);
            while t > 0 {
                t -= 1;
                v = self.link(v);
                let w = self.disc_item_width(v, "disc1")?;
                self.par.break_width[1] = self.par.break_width[1].wrapping_sub(w);
            }
            while s != NULL {
                let w = self.disc_item_width(s, "disc2")?;
                self.par.break_width[1] = self.par.break_width[1].wrapping_add(w);
                s = self.link(s);
            }
            self.par.break_width[1] = self.par.break_width[1].wrapping_add(self.par.disc_width);
            if self.post_break(cur_p) == NULL {
                s = self.link(v);
            }
        }
        while s != NULL {
            if self.is_char_node(s) {
                break;
            }
            match self.type_(s) {
                GLUE_NODE => {
                    // 838
                    let v = self.glue_ptr(s);
                    let order = 2 + self.stretch_order(v) as usize;
                    let (width, stretch, shrink) = (self.width(v), self.stretch(v), self.shrink(v));
                    let break_width = &mut self.par.break_width;
                    break_width[1] = break_width[1].wrapping_sub(width);
                    break_width[order] = break_width[order].wrapping_sub(stretch);
                    break_width[6] = break_width[6].wrapping_sub(shrink);
                }
                PENALTY_NODE => {}
                MATH_NODE => {
                    let w = self.width(s);
                    self.par.break_width[1] = self.par.break_width[1].wrapping_sub(w);
                }
                KERN_NODE => {
                    if self.subtype(s) != EXPLICIT {
                        break;
                    }
                    let w = self.width(s);
                    self.par.break_width[1] = self.par.break_width[1].wrapping_sub(w);
                }
                _ => break,
            }
            s = self.link(s);
        }
        Ok(())
    }

    /// 845: puts a new active node with its passive node between `prev_r` and `r`.
    fn insert_active(&mut self, prev_r: Ptr, r: Ptr, fit_class: i32, break_type: i32) -> Ptr {
        let fit = fit_class as usize;
        let q = self.get_node(PASSIVE_NODE_SIZE);
        self.set_link(q, self.par.passive);
        self.par.passive = q;
        self.set_cur_break(q, self.par.cur_p);
        self.par.pass_number += 1;
        self.set_serial(q, self.par.pass_number);
        self.set_prev_break(q, self.par.best_place[fit]);
        self.par.micro.keep_break();
        let q = self.get_node(ACTIVE_NODE_SIZE);
        self.set_break_node(q, self.par.passive);
        self.set_line_number(q, self.par.best_pl_line[fit].wrapping_add(1));
        self.set_fitness(q, fit_class);
        self.set_type(q, break_type);
        self.set_total_demerits(q, self.par.minimal_demerits[fit]);
        self.set_link(q, r);
        self.set_link(prev_r, q);
        self.par.fit.keep_line(fit);
        if self.tracing_paragraphs() > 0 {
            // 846
            let passive = self.par.passive;
            self.print_nl("@@");
            self.print_int(self.serial(passive));
            self.print_s(": line ");
            self.print_int(self.line_number(q).wrapping_sub(1));
            self.print_char(i32::from(b'.'));
            self.print_int(fit_class);
            if break_type == HYPHENATED {
                self.print_char(i32::from(b'-'));
            }
            self.print_s(" t=");
            self.print_int(self.total_demerits(q));
            self.print_line_fit();
            self.print_s(" -> @@");
            if self.prev_break(passive) == NULL {
                self.print_char(i32::from(b'0'));
            } else {
                self.print_int(self.serial(self.prev_break(passive)));
            }
        }
        q
    }

    /// 829: finds out whether `cur_p` is a feasible breakpoint, by looking at the
    /// lines that would run from the active nodes to `cur_p`.
    pub fn try_break(&mut self, pi: i32, break_type: i32) -> R {
        // 831
        let pi = if pi.wrapping_abs() < INF_PENALTY {
            pi
        } else if pi > 0 {
            self.update_printed_node();
            return Ok(());
        } else {
            EJECT_PENALTY
        };
        let tracing = self.tracing_paragraphs() > 0;
        let threshold = self.par.threshold;
        let easy_line = self.par.easy_line;
        let mut no_break_yet = true;
        let mut prev_r = ACTIVE;
        let mut prev_prev_r = NULL;
        let mut old_l = 0;
        let mut line_width = 0;
        let mut cur_active_width = self.par.active_width;
        loop {
            let mut r = self.link(prev_r);
            // 832
            if self.type_(r) == DELTA_NODE {
                self.update_width(&mut cur_active_width, r);
                prev_prev_r = prev_r;
                prev_r = r;
                continue;
            }
            // 835
            let l = self.line_number(r);
            if l > old_l {
                if self.par.minimum_demerits < AWFUL_BAD && (old_l != easy_line || r == LAST_ACTIVE)
                {
                    // 836
                    if no_break_yet {
                        no_break_yet = false;
                        self.compute_break_width(break_type)?;
                        self.compute_break_give(break_type);
                    }
                    let break_width = self.par.break_width;
                    // 843
                    if self.type_(prev_r) == DELTA_NODE {
                        for k in 1..7 {
                            let q = prev_r + k as i32;
                            let w = self
                                .mem_sc(q)
                                .wrapping_sub(cur_active_width[k])
                                .wrapping_add(break_width[k]);
                            self.set_mem_sc(q, w);
                        }
                    } else if prev_r == ACTIVE {
                        self.par.active_width = break_width;
                    } else {
                        let q = self.insert_delta(prev_r, r, &cur_active_width, &break_width);
                        prev_prev_r = prev_r;
                        prev_r = q;
                    }
                    let extra = self.adj_demerits().wrapping_abs();
                    let minimum = self.par.minimum_demerits;
                    let limit = if extra >= AWFUL_BAD.wrapping_sub(minimum) {
                        AWFUL_BAD - 1
                    } else {
                        minimum.wrapping_add(extra)
                    };
                    for fit_class in VERY_LOOSE_FIT..=TIGHT_FIT {
                        if self.par.minimal_demerits[fit_class as usize] <= limit {
                            prev_r = self.insert_active(prev_r, r, fit_class, break_type);
                        }
                        self.par.minimal_demerits[fit_class as usize] = AWFUL_BAD;
                    }
                    self.par.minimum_demerits = AWFUL_BAD;
                    // 844
                    if r != LAST_ACTIVE {
                        let q = self.insert_delta(prev_r, r, &break_width, &cur_active_width);
                        prev_prev_r = prev_r;
                        prev_r = q;
                    }
                }
                if r == LAST_ACTIVE {
                    break;
                }
                // 850
                if l > easy_line {
                    line_width = self.par.second_width;
                    old_l = MAX_HALFWORD - 1;
                } else {
                    old_l = l;
                    line_width = if l > self.par.last_special_line {
                        self.par.second_width
                    } else if self.par_shape_ptr() == NULL {
                        self.par.first_width
                    } else {
                        self.mem_sc(self.par_shape_ptr() + 2 * l)
                    };
                }
            }
            // 851
            let mut artificial_demerits = false;
            let mut feasible = true;
            let node_r_stays_active;
            let mut shortfall = line_width.wrapping_sub(cur_active_width[1]);
            if self.par.micro.active() {
                shortfall = self.micro_shortfall(r, shortfall)?;
            }
            let mut b;
            let mut fit_class;
            if shortfall > 0 {
                // 852
                if cur_active_width[3] != 0 || cur_active_width[4] != 0 || cur_active_width[5] != 0
                {
                    b = 0;
                    fit_class = DECENT_FIT;
                } else if shortfall > 7_230_584 && cur_active_width[2] < 1_663_497 {
                    b = INF_BAD;
                    fit_class = VERY_LOOSE_FIT;
                } else {
                    b = self.badness(shortfall, cur_active_width[2]);
                    fit_class = if b > 99 {
                        VERY_LOOSE_FIT
                    } else if b > 12 {
                        LOOSE_FIT
                    } else {
                        DECENT_FIT
                    };
                }
            } else {
                // 853
                let excess = shortfall.wrapping_neg();
                b = if excess > cur_active_width[6] {
                    INF_BAD + 1
                } else {
                    self.badness(excess, cur_active_width[6])
                };
                fit_class = if b > 12 { TIGHT_FIT } else { DECENT_FIT };
            }
            if self.par.fit.active {
                (b, fit_class) = self.fit_line(r, shortfall, &cur_active_width, b, fit_class);
            }
            if b > INF_BAD || pi == EJECT_PENALTY {
                // 854
                if self.par.final_pass
                    && self.par.minimum_demerits == AWFUL_BAD
                    && self.link(r) == LAST_ACTIVE
                    && prev_r == ACTIVE
                {
                    artificial_demerits = true;
                } else if b > threshold {
                    feasible = false;
                }
                node_r_stays_active = false;
            } else {
                prev_r = r;
                if b > threshold {
                    continue;
                }
                node_r_stays_active = true;
            }
            if feasible {
                // 855
                let mut d = 0;
                if !artificial_demerits {
                    // 859
                    d = self.line_penalty().wrapping_add(b);
                    d = if d.wrapping_abs() >= 10000 {
                        100_000_000
                    } else {
                        d.wrapping_mul(d)
                    };
                    if pi > 0 {
                        d += pi * pi;
                    } else if pi != 0 && pi > EJECT_PENALTY {
                        d -= pi * pi;
                    }
                    if break_type == HYPHENATED && self.type_(r) == HYPHENATED {
                        let extra = if self.par.cur_p != NULL {
                            self.double_hyphen_demerits()
                        } else {
                            self.final_hyphen_demerits()
                        };
                        d = d.wrapping_add(extra);
                    }
                    if (fit_class - self.fitness(r)).abs() > 1 {
                        d = d.wrapping_add(self.adj_demerits());
                    }
                }
                if tracing {
                    self.print_feasible_break(r, b, pi, d, artificial_demerits);
                }
                d = d.wrapping_add(self.total_demerits(r));
                let fit = fit_class as usize;
                if d <= self.par.minimal_demerits[fit] {
                    self.par.minimal_demerits[fit] = d;
                    self.par.best_place[fit] = self.break_node(r);
                    self.par.best_pl_line[fit] = l;
                    self.par.fit.set_best(fit);
                    if d < self.par.minimum_demerits {
                        self.par.minimum_demerits = d;
                    }
                }
                if node_r_stays_active {
                    continue;
                }
            }
            // 860
            self.set_link(prev_r, self.link(r));
            self.free_node(r, ACTIVE_NODE_SIZE);
            if prev_r == ACTIVE {
                // 861
                r = self.link(ACTIVE);
                if self.type_(r) == DELTA_NODE {
                    let mut active_width = self.par.active_width;
                    self.update_width(&mut active_width, r);
                    self.par.active_width = active_width;
                    cur_active_width = active_width;
                    self.set_link(ACTIVE, self.link(r));
                    self.free_node(r, DELTA_NODE_SIZE);
                }
            } else if self.type_(prev_r) == DELTA_NODE {
                r = self.link(prev_r);
                if r == LAST_ACTIVE {
                    for (k, w) in cur_active_width.iter_mut().enumerate().skip(1) {
                        *w = w.wrapping_sub(self.mem_sc(prev_r + k as i32));
                    }
                    self.set_link(prev_prev_r, LAST_ACTIVE);
                    self.free_node(prev_r, DELTA_NODE_SIZE);
                    prev_r = prev_prev_r;
                } else if self.type_(r) == DELTA_NODE {
                    self.update_width(&mut cur_active_width, r);
                    for k in 1..7 {
                        let w = self.mem_sc(prev_r + k).wrapping_add(self.mem_sc(r + k));
                        self.set_mem_sc(prev_r + k, w);
                    }
                    self.set_link(prev_r, self.link(r));
                    self.free_node(r, DELTA_NODE_SIZE);
                }
            }
        }
        self.update_printed_node();
        Ok(())
    }

    /// 856
    #[cold]
    fn print_feasible_break(&mut self, r: Ptr, b: i32, pi: i32, d: i32, artificial_demerits: bool) {
        let cur_p = self.par.cur_p;
        if self.par.printed_node != cur_p {
            // 857
            self.print_nl("");
            if cur_p == NULL {
                self.short_display(self.link(self.par.printed_node));
            } else {
                let save_link = self.link(cur_p);
                self.set_link(cur_p, NULL);
                self.print_nl("");
                self.short_display(self.link(self.par.printed_node));
                self.set_link(cur_p, save_link);
            }
            self.par.printed_node = cur_p;
        }
        self.print_nl("@");
        if cur_p == NULL {
            self.print_esc("par");
        } else {
            match self.type_(cur_p) {
                GLUE_NODE => {}
                PENALTY_NODE => self.print_esc("penalty"),
                DISC_NODE => self.print_esc("discretionary"),
                KERN_NODE => self.print_esc("kern"),
                _ => self.print_esc("math"),
            }
        }
        self.print_s(" via @@");
        if self.break_node(r) == NULL {
            self.print_char(i32::from(b'0'));
        } else {
            self.print_int(self.serial(self.break_node(r)));
        }
        self.print_s(" b=");
        if b > INF_BAD {
            self.print_char(i32::from(b'*'));
        } else {
            self.print_int(b);
        }
        self.print_s(" p=");
        self.print_int(pi);
        self.print_s(" d=");
        if artificial_demerits {
            self.print_char(i32::from(b'*'));
        } else {
            self.print_int(d);
        }
    }

    /// 858: skips the replacement text of a discretionary that was just printed.
    #[inline]
    fn update_printed_node(&mut self) {
        let cur_p = self.par.cur_p;
        if cur_p == self.par.printed_node && cur_p != NULL && self.type_(cur_p) == DISC_NODE {
            let mut t = self.replace_count(cur_p);
            while t > 0 {
                t -= 1;
                self.par.printed_node = self.link(self.par.printed_node);
            }
        }
    }

    // --- finding the breakpoints ------------------------------------------------

    /// 815
    pub fn line_break(&mut self, before_display: bool) -> R {
        self.pack_begin_line = self.cur_list.mode_line;
        let segments = self.cur_list.open_segments;
        self.start_line_breaking()?;
        self.cur_list.open_segments = segments;
        self.find_breakpoints()?;
        // 876
        self.post_line_break(before_display)?;
        if !before_display {
            self.forget_segments();
        }
        self.free_break_nodes();
        self.pack_begin_line = Line::default();
        Ok(())
    }

    /// 816, 827, 834, 848: gets ready to start line breaking.
    fn start_line_breaking(&mut self) -> R {
        // 816
        let tail = self.cur_list.tail;
        if self.is_char_node(tail) || self.type_(tail) != GLUE_NODE {
            let p = self.new_penalty(INF_PENALTY);
            self.tail_append(p);
        } else {
            self.set_type(tail, PENALTY_NODE);
            self.delete_glue_ref(self.glue_ptr(tail));
            self.flush_node_list(self.leader_ptr(tail));
            self.set_penalty(tail, INF_PENALTY);
        }
        let p = self.new_param_glue(PAR_FILL_SKIP_CODE);
        self.set_link(self.cur_list.tail, p);
        self.par.fit.fill_node = p;
        #[cfg(feature = "luatex")]
        self.lua_list_filter(self.link(self.cur_list.head), None)?;
        self.set_link(TEMP_HEAD, self.link(self.cur_list.head));
        let prev_graf = self.cur_list.prev_graf;
        self.hyphen.init_cur_lang = prev_graf % 0o200000;
        self.hyphen.init_l_hyf = prev_graf / 0o20000000;
        self.hyphen.init_r_hyf = (prev_graf / 0o200000) % 0o100;
        self.pop_nest();
        // 827
        self.par.no_shrink_error_yet = true;
        let q = self.check_shrinkage(self.left_skip())?;
        self.set_equiv(GLUE_BASE + LEFT_SKIP_CODE, q);
        let r = self.check_shrinkage(self.right_skip())?;
        self.set_equiv(GLUE_BASE + RIGHT_SKIP_CODE, r);
        let mut background: Widths = [0; 7];
        background[1] = self.width(q).wrapping_add(self.width(r));
        background[2 + self.stretch_order(q) as usize] = self.stretch(q);
        let order = 2 + self.stretch_order(r) as usize;
        background[order] = background[order].wrapping_add(self.stretch(r));
        background[6] = self.shrink(q).wrapping_add(self.shrink(r));
        self.par.background = background;
        self.start_last_line_fit();
        self.start_par_micro();
        // 834
        self.par.minimum_demerits = AWFUL_BAD;
        self.par.minimal_demerits = [AWFUL_BAD; 4];
        // 848
        let shape = self.par_shape_ptr();
        let (hsize, hang_indent, hang_after) =
            (self.hsize(), self.hang_indent(), self.hang_after());
        if shape != NULL {
            let last = self.info(shape) - 1;
            self.par.last_special_line = last;
            self.par.second_width = self.mem_sc(shape + 2 * (last + 1));
            self.par.second_indent = self.mem_sc(shape + 2 * last + 1);
        } else if hang_indent == 0 {
            self.par.last_special_line = 0;
            self.par.second_width = hsize;
            self.par.second_indent = 0;
        } else {
            // 849
            self.par.last_special_line = hang_after.wrapping_abs();
            let hanging_width = hsize.wrapping_sub(hang_indent.wrapping_abs());
            let hanging_indent = hang_indent.max(0);
            if hang_after < 0 {
                self.par.first_width = hanging_width;
                self.par.first_indent = hanging_indent;
                self.par.second_width = hsize;
                self.par.second_indent = 0;
            } else {
                self.par.first_width = hsize;
                self.par.first_indent = 0;
                self.par.second_width = hanging_width;
                self.par.second_indent = hanging_indent;
            }
        }
        self.par.easy_line = if self.looseness() == 0 {
            self.par.last_special_line
        } else {
            MAX_HALFWORD
        };
        Ok(())
    }

    /// 863
    fn find_breakpoints(&mut self) -> R {
        let tracing = self.tracing_paragraphs() > 0;
        self.par.threshold = self.pretolerance();
        if self.par.threshold >= 0 {
            if tracing {
                self.begin_diagnostic();
                self.print_nl("@firstpass");
            }
            self.par.second_pass = false;
            self.par.final_pass = false;
        } else {
            self.par.threshold = self.tolerance();
            self.par.second_pass = true;
            self.par.final_pass = self.emergency_stretch() <= 0;
            if tracing {
                self.begin_diagnostic();
            }
        }
        loop {
            if self.par.threshold > INF_BAD {
                self.par.threshold = INF_BAD;
            }
            if self.par.second_pass {
                // 891
                if self.hyph.trie_not_ready {
                    self.init_trie()?;
                }
                self.cur_lang = self.hyphen.init_cur_lang;
                self.l_hyf = self.hyphen.init_l_hyf;
                self.r_hyf = self.hyphen.init_r_hyf;
            }
            // 864
            let q = self.get_node(ACTIVE_NODE_SIZE);
            self.set_type(q, UNHYPHENATED);
            self.set_fitness(q, DECENT_FIT);
            self.set_link(q, LAST_ACTIVE);
            self.set_break_node(q, NULL);
            self.set_line_number(q, self.cur_list.prev_graf.wrapping_add(1));
            self.set_total_demerits(q, 0);
            self.set_link(ACTIVE, q);
            self.par.active_width = self.par.background;
            self.par.passive = NULL;
            self.par.printed_node = TEMP_HEAD;
            self.par.pass_number = 0;
            self.par.fit.start_pass();
            self.par.micro.start_pass();
            self.font_in_short_display = NULL_FONT;

            self.par.cur_p = self.link(TEMP_HEAD);
            self.visit_breakpoints()?;
            if self.par.cur_p == NULL && self.try_last_break()? {
                break;
            }
            self.free_break_nodes();
            if !self.par.second_pass {
                if tracing {
                    self.print_nl("@secondpass");
                }
                self.par.threshold = self.tolerance();
                self.par.second_pass = true;
                self.par.final_pass = self.emergency_stretch() <= 0;
            } else {
                if tracing {
                    self.print_nl("@emergencypass");
                }
                self.par.background[2] =
                    self.par.background[2].wrapping_add(self.emergency_stretch());
                self.par.final_pass = true;
            }
        }
        if tracing {
            self.end_diagnostic(true);
            self.normalize_selector()?;
        }
        self.adjust_last_line();
        Ok(())
    }

    /// 865
    fn free_break_nodes(&mut self) {
        let mut q = self.link(ACTIVE);
        while q != LAST_ACTIVE {
            let next = self.link(q);
            if self.type_(q) == DELTA_NODE {
                self.free_node(q, DELTA_NODE_SIZE);
            } else {
                self.free_node(q, ACTIVE_NODE_SIZE);
            }
            q = next;
        }
        q = self.par.passive;
        while q != NULL {
            let next = self.link(q);
            self.free_node(q, PASSIVE_NODE_SIZE);
            q = next;
        }
        self.par.cur_p = q;
    }

    /// 866: `act_width:=act_width+w`
    #[inline(always)]
    fn add_act_width(&mut self, w: Scaled) {
        self.par.active_width[1] = self.par.active_width[1].wrapping_add(w);
    }

    /// 866
    fn kern_break(&mut self, auto_breaking: bool) -> R {
        let cur_p = self.par.cur_p;
        let next = self.link(cur_p);
        if !self.is_char_node(next) && auto_breaking && self.type_(next) == GLUE_NODE {
            self.try_break(0, UNHYPHENATED)?;
        }
        self.add_act_width(self.width(cur_p));
        Ok(())
    }

    /// 863, 866: runs `cur_p` through the paragraph and calls `try_break` at each
    /// legal breakpoint, until the end of the list or until no line fits any more.
    fn visit_breakpoints(&mut self) -> R {
        let mut auto_breaking = true;
        // Glue at the beginning is not a legal breakpoint.
        let mut prev_p = self.par.cur_p;
        while self.par.cur_p != NULL && self.link(ACTIVE) != LAST_ACTIVE {
            if self.is_char_node(self.par.cur_p) {
                prev_p = self.par.cur_p;
                self.pass_characters();
                if self.par.micro.active() {
                    prev_p = self.pass_character_nodes(prev_p, self.par.cur_p)?;
                }
            }
            let cur_p = self.par.cur_p;
            match self.type_(cur_p) {
                HLIST_NODE | VLIST_NODE | RULE_NODE => self.add_act_width(self.width(cur_p)),
                WHATSIT_NODE if self.is_sized_whatsit(cur_p) => {
                    self.add_act_width(self.width(cur_p));
                }
                WHATSIT_NODE => self.adv_past(cur_p), // 1362
                GLUE_NODE => {
                    // 868
                    if auto_breaking
                        && (self.is_char_node(prev_p)
                            || self.precedes_break(prev_p)
                            || (self.type_(prev_p) == KERN_NODE
                                && self.subtype(prev_p) != EXPLICIT))
                    {
                        self.try_break(0, UNHYPHENATED)?;
                    }
                    let q = self.check_shrinkage(self.glue_ptr(cur_p))?;
                    self.set_glue_ptr(cur_p, q);
                    let order = 2 + self.stretch_order(q) as usize;
                    let (width, stretch, shrink) = (self.width(q), self.stretch(q), self.shrink(q));
                    let active_width = &mut self.par.active_width;
                    active_width[1] = active_width[1].wrapping_add(width);
                    active_width[order] = active_width[order].wrapping_add(stretch);
                    active_width[6] = active_width[6].wrapping_add(shrink);
                    if self.par.second_pass && auto_breaking {
                        self.hyphenate_next_word(cur_p)?;
                    }
                }
                KERN_NODE => {
                    if self.subtype(cur_p) == EXPLICIT {
                        self.kern_break(auto_breaking)?;
                    } else {
                        self.add_act_width(self.width(cur_p));
                    }
                }
                LIGATURE_NODE => {
                    self.add_act_width(self.char_word_width(self.lig_char(cur_p)));
                }
                DISC_NODE => {
                    // 869
                    let mut s = self.pre_break(cur_p);
                    self.par.disc_width = 0;
                    if s == NULL {
                        self.try_break(self.ex_hyphen_penalty(), HYPHENATED)?;
                    } else {
                        while s != NULL {
                            let w = self.disc_item_width(s, "disc3")?;
                            self.par.disc_width = self.par.disc_width.wrapping_add(w);
                            s = self.link(s);
                        }
                        self.add_act_width(self.par.disc_width);
                        self.try_break_after(self.pre_break(cur_p), self.hyphen_penalty())?;
                        self.add_act_width(self.par.disc_width.wrapping_neg());
                    }
                    let mut r = self.replace_count(cur_p);
                    s = self.link(cur_p);
                    if self.par.micro.active() {
                        self.pass_node(prev_p, cur_p)?;
                        self.pass_nodes(s, r)?;
                    }
                    while r > 0 {
                        let w = self.disc_item_width(s, "disc4")?;
                        self.add_act_width(w);
                        r -= 1;
                        s = self.link(s);
                    }
                    prev_p = cur_p;
                    self.par.cur_p = s;
                    continue;
                }
                MATH_NODE => {
                    if let Some(starts) = formula_boundary(self.subtype(cur_p)) {
                        auto_breaking = !starts;
                    }
                    self.kern_break(auto_breaking)?;
                }
                PENALTY_NODE => self.try_break(self.penalty(cur_p), UNHYPHENATED)?,
                MARK_NODE | INS_NODE | ADJUST_NODE => {}
                _ => return self.confusion("paragraph"),
            }
            if self.par.micro.active() {
                self.pass_node(prev_p, cur_p)?;
            }
            prev_p = cur_p;
            self.par.cur_p = self.link(cur_p);
        }
        Ok(())
    }

    /// 867: advances `cur_p` to the node behind the present string of characters.
    /// The glue at the end of the paragraph makes sure that there is one.
    fn pass_characters(&mut self) {
        let mut p = self.par.cur_p;
        let mut act_width = self.par.active_width[1];
        // Bases of the font `f`, looked up again only when the font changes.
        let mut f = -1;
        let (mut char_base, mut width_base) = (0, 0);
        loop {
            let word = self.mem.get(p);
            if word.b0() != f {
                f = word.b0();
                let font = self.fnt(f);
                (char_base, width_base) = (font.char_base, font.width_base);
            }
            let info = self.font_info.get(char_base + word.b1());
            act_width = act_width.wrapping_add(self.font_info.get(width_base + info.b0()).int());
            p = word.rh();
            if !self.is_char_node(p) {
                break;
            }
        }
        self.par.active_width[1] = act_width;
        self.par.cur_p = p;
    }

    /// 873: tries the break at the end of the paragraph. True when the desired
    /// breakpoints have been found.
    fn try_last_break(&mut self) -> R<bool> {
        self.try_break(EJECT_PENALTY, HYPHENATED)?;
        if self.link(ACTIVE) == LAST_ACTIVE {
            return Ok(false);
        }
        // 874
        let mut r = self.link(ACTIVE);
        self.par.fewest_demerits = AWFUL_BAD;
        while r != LAST_ACTIVE {
            if self.type_(r) != DELTA_NODE && self.total_demerits(r) < self.par.fewest_demerits {
                self.par.fewest_demerits = self.total_demerits(r);
                self.par.best_bet = r;
            }
            r = self.link(r);
        }
        self.par.best_line = self.line_number(self.par.best_bet);
        let looseness = self.looseness();
        if looseness == 0 {
            return Ok(true);
        }
        // 875
        r = self.link(ACTIVE);
        self.par.actual_looseness = 0;
        while r != LAST_ACTIVE {
            if self.type_(r) != DELTA_NODE {
                let line_diff = self.line_number(r).wrapping_sub(self.par.best_line);
                self.par.line_diff = line_diff;
                let actual = self.par.actual_looseness;
                if (line_diff < actual && looseness <= line_diff)
                    || (line_diff > actual && looseness >= line_diff)
                {
                    self.par.best_bet = r;
                    self.par.actual_looseness = line_diff;
                    self.par.fewest_demerits = self.total_demerits(r);
                } else if line_diff == actual && self.total_demerits(r) < self.par.fewest_demerits {
                    self.par.best_bet = r;
                    self.par.fewest_demerits = self.total_demerits(r);
                }
            }
            r = self.link(r);
        }
        self.par.best_line = self.line_number(self.par.best_bet);
        Ok(self.par.actual_looseness == looseness || self.par.final_pass)
    }

    // --- making the lines ---------------------------------------------------------

    /// 877
    pub fn post_line_break(&mut self, before_display: bool) -> R {
        // 878: `prev_break` becomes `next_break`
        let mut q = self.break_node(self.par.best_bet);
        let mut cur_p = NULL;
        loop {
            let r = q;
            q = self.prev_break(q);
            self.set_prev_break(r, cur_p);
            cur_p = r;
            if q == NULL {
                break;
            }
        }
        self.par.cur_p = cur_p;
        let mut cur_line = self.cur_list.prev_graf.wrapping_add(1);
        loop {
            let post_disc_break = self.justify_line(cur_line, before_display)?;
            cur_line = cur_line.wrapping_add(1);
            self.par.cur_p = self.prev_break(self.par.cur_p);
            if self.par.cur_p == NULL {
                break;
            }
            if !post_disc_break {
                // 879
                let mut r = TEMP_HEAD;
                let mut q;
                loop {
                    q = self.link(r);
                    if q == self.cur_break(self.par.cur_p)
                        || self.is_char_node(q)
                        || self.non_discardable(q)
                        || (self.type_(q) == KERN_NODE && self.subtype(q) != EXPLICIT)
                    {
                        break;
                    }
                    if self.type_(q) == MATH_NODE && self.directions_enabled() {
                        self.follow_segment(q)?;
                    }
                    r = q;
                }
                if r != TEMP_HEAD {
                    self.set_link(r, NULL);
                    self.flush_node_list(self.link(TEMP_HEAD));
                    self.set_link(TEMP_HEAD, q);
                }
            }
        }
        if cur_line != self.par.best_line || self.link(TEMP_HEAD) != NULL {
            return self.confusion("line breaking");
        }
        self.cur_list.prev_graf = self.par.best_line.wrapping_sub(1);
        Ok(())
    }

    /// 880: justifies the line that ends at breakpoint `cur_p` and appends it to the
    /// vertical list. Returns `post_disc_break`: the line ends at a discretionary
    /// whose post-break text is not empty.
    fn justify_line(&mut self, cur_line: i32, before_display: bool) -> R<bool> {
        // 881
        let mut q = self.cur_break(self.par.cur_p);
        let mut disc_break = false;
        let mut post_disc_break = false;
        let mut needs_right_skip = true;
        let mut before_glue = NULL;
        let directions = self.directions_enabled();
        if directions {
            let start = self.link(TEMP_HEAD);
            self.reopen_segments();
            before_glue = self.follow_line(start, q)?;
        }
        if q == NULL {
            q = TEMP_HEAD;
            while self.link(q) != NULL {
                q = self.link(q);
            }
        } else {
            match self.type_(q) {
                GLUE_NODE => {
                    self.delete_glue_ref(self.glue_ptr(q));
                    self.set_glue_ptr(q, self.right_skip());
                    self.set_subtype(q, RIGHT_SKIP_CODE + 1);
                    self.add_glue_ref(self.right_skip());
                    needs_right_skip = false;
                }
                DISC_NODE => {
                    // 882
                    let mut t = self.replace_count(q);
                    let mut r;
                    // 883
                    if t == 0 {
                        r = self.link(q);
                    } else {
                        r = q;
                        while t > 1 {
                            r = self.link(r);
                            t -= 1;
                        }
                        let s = self.link(r);
                        r = self.link(s);
                        self.set_link(s, NULL);
                        self.flush_node_list(self.link(q));
                        self.set_replace_count(q, 0);
                    }
                    if self.post_break(q) != NULL {
                        // 884
                        let mut s = self.post_break(q);
                        while self.link(s) != NULL {
                            s = self.link(s);
                        }
                        self.set_link(s, r);
                        r = self.post_break(q);
                        self.set_post_break(q, NULL);
                        post_disc_break = true;
                    }
                    if self.pre_break(q) != NULL {
                        // 885
                        let mut s = self.pre_break(q);
                        self.set_link(q, s);
                        while self.link(s) != NULL {
                            s = self.link(s);
                        }
                        self.set_pre_break(q, NULL);
                        q = s;
                    }
                    self.set_link(q, r);
                    disc_break = true;
                }
                MATH_NODE | KERN_NODE => self.set_width(q, 0),
                _ => {}
            }
        }
        if directions && needs_right_skip {
            q = self.close_segments(q);
        } else if directions {
            self.close_segments(before_glue);
        }
        if needs_right_skip {
            // 886
            let r = self.new_param_glue(RIGHT_SKIP_CODE);
            self.set_link(r, self.link(q));
            self.set_link(q, r);
            q = r;
        }
        // 887
        let r = self.link(q);
        self.set_link(q, NULL);
        q = self.link(TEMP_HEAD);
        self.set_link(TEMP_HEAD, r);
        if self.left_skip() != ZERO_GLUE {
            let r = self.new_param_glue(LEFT_SKIP_CODE);
            self.set_link(r, q);
            q = r;
        }
        // 889
        let (cur_width, cur_indent) = if cur_line > self.par.last_special_line {
            (self.par.second_width, self.par.second_indent)
        } else if self.par_shape_ptr() == NULL {
            (self.par.first_width, self.par.first_indent)
        } else {
            let entry = self.par_shape_ptr() + cur_line.wrapping_mul(2);
            (self.mem_sc(entry), self.mem_sc(entry - 1))
        };
        self.adjust_tail = ADJUST_HEAD;
        self.just_box = if self.config.extended {
            self.pack_line(q, cur_width, self.cur_break(self.par.cur_p))?
        } else {
            self.hpack(q, cur_width, EXACTLY)?
        };
        self.set_shift_amount(self.just_box, cur_indent);
        if self.config.extended {
            let is_first = cur_line == self.cur_list.prev_graf.wrapping_add(1);
            self.set_line_dimensions(is_first, cur_line.wrapping_add(1) == self.par.best_line);
        }
        // 888
        self.append_to_vlist(self.just_box);
        if self.adjust_tail != ADJUST_HEAD {
            self.set_link(self.cur_list.tail, self.link(ADJUST_HEAD));
            self.cur_list.tail = self.adjust_tail;
        }
        self.adjust_tail = NULL;
        // 890
        if cur_line.wrapping_add(1) != self.par.best_line {
            let mut pen = self.penalty_after_line(cur_line, before_display);
            if disc_break {
                pen = pen.wrapping_add(self.broken_penalty());
            }
            if pen != 0 {
                let r = self.new_penalty(pen);
                self.tail_append(r);
            }
        }
        Ok(post_disc_break)
    }
}
