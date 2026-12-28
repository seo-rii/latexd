//! The page builder and the call of the output routine (part 45).

use crate::constants::*;
use crate::state::*;

/// Indices of `page_so_far` (982).
const GOAL: usize = 0;
const TOTAL: usize = 1;
const SHRINK: usize = 6;
const DEPTH: usize = 7;

const TOP_MARK: usize = TOP_MARK_CODE as usize;
const FIRST_MARK: usize = FIRST_MARK_CODE as usize;
const BOT_MARK: usize = BOT_MARK_CODE as usize;

/// What `build_page` does with a node of the contribution list (997, 1000).
enum Step {
    /// A legal breakpoint with this penalty.
    Break(i32),
    UpdateHeights,
    Contribute,
    /// `done1`: the node disappears.
    Recycle,
}

impl Engine {
    /// 985
    pub fn print_totals(&mut self) {
        self.print_scaled(self.page_so_far[TOTAL]);
        for (k, unit) in [(2, ""), (3, "fil"), (4, "fill"), (5, "filll")] {
            if self.page_so_far[k] != 0 {
                self.print_s(" plus ");
                self.print_scaled(self.page_so_far[k]);
                self.print_s(unit);
            }
        }
        if self.page_so_far[SHRINK] != 0 {
            self.print_s(" minus ");
            self.print_scaled(self.page_so_far[SHRINK]);
        }
    }

    /// The part of a page that material of size `size` for insertion class `n`
    /// takes: `size` times `\count n`/1000 (1008 to 1010).
    fn scale_insertion(&mut self, n: i32, size: Scaled) -> Scaled {
        if self.count(n) == 1000 {
            size
        } else {
            self.x_over_n(size, 1000).wrapping_mul(self.count(n))
        }
    }

    /// 987
    pub fn freeze_page_specs(&mut self, s: i32) {
        self.page_contents = s;
        self.page_max_depth = self.max_depth();
        self.page_so_far = [0; 8];
        self.page_so_far[GOAL] = self.vsize();
        self.least_page_cost = AWFUL_BAD;
        if self.tracing_pages() > 0 {
            self.begin_diagnostic();
            self.print_nl("%% goal height=");
            self.print_scaled(self.page_so_far[GOAL]);
            self.print_s(", max depth=");
            self.print_scaled(self.page_max_depth);
            self.end_diagnostic(false);
        }
    }

    /// 991: also part of the initialization (215).
    pub fn start_new_page(&mut self) {
        self.page_contents = EMPTY;
        self.page_tail = PAGE_HEAD;
        self.set_link(PAGE_HEAD, NULL);
        self.last_glue = MAX_HALFWORD;
        self.last_penalty = 0;
        self.last_kern = 0;
        self.page_so_far[DEPTH] = 0;
        self.page_max_depth = 0;
    }

    /// 992
    pub fn box_error(&mut self, n: i32) -> R {
        self.error()?;
        self.begin_diagnostic();
        self.print_nl("The following box has been deleted:");
        self.show_box(self.box_(n));
        self.end_diagnostic(true);
        self.flush_node_list(self.box_(n));
        self.set_box(n, NULL);
        Ok(())
    }

    /// 993
    pub fn ensure_vbox(&mut self, n: i32) -> R {
        let p = self.box_(n);
        if p != NULL && self.type_(p) == HLIST_NODE {
            self.print_err("Insertions can only be added to a vbox");
            self.help(&[
                "Tut tut: You're trying to \\insert into a",
                "\\box register that now contains an \\hbox.",
                "Proceed, and I'll discard its present contents.",
            ]);
            self.box_error(n)?;
        }
        Ok(())
    }

    /// 995: `contrib_tail:=p`, the tail of the outermost list.
    fn set_contrib_tail(&mut self, p: Ptr) {
        match self.nest.first_mut() {
            Some(outermost) => outermost.tail = p,
            None => self.cur_list.tail = p,
        }
    }

    /// 994
    pub fn build_page(&mut self) -> R {
        if self.link(CONTRIB_HEAD) == NULL || self.output_active {
            return Ok(());
        }
        loop {
            let p = self.link(CONTRIB_HEAD);
            // 996
            if self.last_glue != MAX_HALFWORD {
                self.delete_glue_ref(self.last_glue);
            }
            self.last_penalty = 0;
            self.last_kern = 0;
            if self.type_(p) == GLUE_NODE {
                self.last_glue = self.glue_ptr(p);
                self.add_glue_ref(self.last_glue);
            } else {
                self.last_glue = MAX_HALFWORD;
                if self.type_(p) == PENALTY_NODE {
                    self.last_penalty = self.penalty(p);
                } else if self.type_(p) == KERN_NODE {
                    self.last_kern = self.width(p);
                }
            }
            // 997, 1000
            let no_box_yet = self.page_contents < BOX_THERE;
            let step = match self.type_(p) {
                HLIST_NODE | VLIST_NODE | RULE_NODE => {
                    if no_box_yet {
                        // 1001
                        if self.page_contents == EMPTY {
                            self.freeze_page_specs(BOX_THERE);
                        } else {
                            self.page_contents = BOX_THERE;
                        }
                        let q = self.new_skip_param(TOP_SKIP_CODE);
                        self.reduce_top_skip(q, self.height(p));
                        self.set_link(q, p);
                        self.set_link(CONTRIB_HEAD, q);
                        continue;
                    }
                    // 1002
                    self.page_so_far[TOTAL] = self.page_so_far[TOTAL]
                        .wrapping_add(self.page_so_far[DEPTH])
                        .wrapping_add(self.height(p));
                    self.page_so_far[DEPTH] = self.depth(p);
                    Step::Contribute
                }
                WHATSIT_NODE => {
                    // 1364
                    if self.is_sized_whatsit(p) {
                        self.page_so_far[TOTAL] = self.page_so_far[TOTAL]
                            .wrapping_add(self.page_so_far[DEPTH])
                            .wrapping_add(self.height(p));
                        self.page_so_far[DEPTH] = self.depth(p);
                    }
                    Step::Contribute
                }
                GLUE_NODE => {
                    if no_box_yet {
                        Step::Recycle
                    } else if self.precedes_break(self.page_tail) {
                        Step::Break(0)
                    } else {
                        Step::UpdateHeights
                    }
                }
                KERN_NODE => {
                    if no_box_yet {
                        Step::Recycle
                    } else if self.link(p) == NULL {
                        return Ok(());
                    } else if self.type_(self.link(p)) == GLUE_NODE {
                        Step::Break(0)
                    } else {
                        Step::UpdateHeights
                    }
                }
                PENALTY_NODE => {
                    if no_box_yet {
                        Step::Recycle
                    } else {
                        Step::Break(self.penalty(p))
                    }
                }
                MARK_NODE => Step::Contribute,
                INS_NODE => {
                    self.append_insertion(p)?;
                    Step::Contribute
                }
                _ => return self.confusion("page"),
            };
            if let Step::Recycle = step {
                // 999
                self.set_link(CONTRIB_HEAD, self.link(p));
                self.set_link(p, NULL);
                self.flush_node_list(p);
            } else if let Step::Break(pi) = step
                && self.break_page_at(p, pi)?
            {
                if self.output_active {
                    return Ok(()); // the user's output routine will act
                }
                // the page has been shipped out by the default output routine
            } else {
                let update_heights = match step {
                    Step::Break(_) => matches!(self.type_(p), GLUE_NODE..=KERN_NODE),
                    Step::UpdateHeights => true,
                    _ => false,
                };
                if update_heights {
                    self.add_page_glue(p)?;
                }
                // 1003
                if self.page_so_far[DEPTH] > self.page_max_depth {
                    self.page_so_far[TOTAL] = self.page_so_far[TOTAL]
                        .wrapping_add(self.page_so_far[DEPTH])
                        .wrapping_sub(self.page_max_depth);
                    self.page_so_far[DEPTH] = self.page_max_depth;
                }
                // 998
                self.set_link(self.page_tail, p);
                self.page_tail = p;
                self.set_link(CONTRIB_HEAD, self.link(p));
                self.set_link(p, NULL);
            }
            if self.link(CONTRIB_HEAD) == NULL {
                break;
            }
        }
        // 995
        self.set_contrib_tail(CONTRIB_HEAD);
        Ok(())
    }

    /// 1004
    fn add_page_glue(&mut self, p: Ptr) -> R {
        let mut q = p;
        if self.type_(p) != KERN_NODE {
            q = self.glue_ptr(p);
            self.add_page_stretch(q);
            if self.shrink_order(q) != NORMAL && self.shrink(q) != 0 {
                self.print_err("Infinite glue shrinkage found on current page");
                self.help(&[
                    "The page about to be output contains some infinitely",
                    "shrinkable glue, e.g., `\\vss' or `\\vskip 0pt minus 1fil'.",
                    "Such glue doesn't belong there; but you can safely proceed,",
                    "since the offensive shrinkability has been made finite.",
                ]);
                self.error()?;
                q = self.make_shrink_finite(p);
            }
        }
        self.page_so_far[TOTAL] = self.page_so_far[TOTAL]
            .wrapping_add(self.page_so_far[DEPTH])
            .wrapping_add(self.width(q));
        self.page_so_far[DEPTH] = 0;
        Ok(())
    }

    /// 1004, 1009: adds stretch and shrink of the glue specification `q`.
    fn add_page_stretch(&mut self, q: Ptr) {
        let order = 2 + self.stretch_order(q) as usize;
        self.page_so_far[order] = self.page_so_far[order].wrapping_add(self.stretch(q));
        self.page_so_far[SHRINK] = self.page_so_far[SHRINK].wrapping_add(self.shrink(q));
    }

    /// 1005: checks if the breakpoint `p` with penalty `pi` is a new champion.
    /// True if it was time for a page break and `fire_up` has been called.
    fn break_page_at(&mut self, p: Ptr, pi: i32) -> R<bool> {
        if pi >= INF_PENALTY {
            return Ok(false);
        }
        // 1007
        let b = {
            let goal = self.page_so_far[GOAL];
            let total = self.page_so_far[TOTAL];
            if total < goal {
                if self.page_so_far[3] != 0 || self.page_so_far[4] != 0 || self.page_so_far[5] != 0
                {
                    0
                } else {
                    self.badness(goal.wrapping_sub(total), self.page_so_far[2])
                }
            } else if total.wrapping_sub(goal) > self.page_so_far[SHRINK] {
                AWFUL_BAD
            } else {
                self.badness(total.wrapping_sub(goal), self.page_so_far[SHRINK])
            }
        };
        let mut c = if b < AWFUL_BAD {
            if pi <= EJECT_PENALTY {
                pi
            } else if b < INF_BAD {
                (b + pi).wrapping_add(self.insert_penalties)
            } else {
                DEPLORABLE
            }
        } else {
            b
        };
        if self.insert_penalties >= 10000 {
            c = AWFUL_BAD;
        }
        if self.tracing_pages() > 0 {
            // 1006
            self.begin_diagnostic();
            self.print_nl("%");
            self.print_s(" t=");
            self.print_totals();
            self.print_s(" g=");
            self.print_scaled(self.page_so_far[GOAL]);
            self.print_s(" b=");
            if b == AWFUL_BAD {
                self.print_char(i32::from(b'*'));
            } else {
                self.print_int(b);
            }
            self.print_s(" p=");
            self.print_int(pi);
            self.print_s(" c=");
            if c == AWFUL_BAD {
                self.print_char(i32::from(b'*'));
            } else {
                self.print_int(c);
            }
            if c <= self.least_page_cost {
                self.print_char(i32::from(b'#'));
            }
            self.end_diagnostic(false);
        }
        if c <= self.least_page_cost {
            self.best_page_break = p;
            self.best_size = self.page_so_far[GOAL];
            self.least_page_cost = c;
            let mut r = self.link(PAGE_INS_HEAD);
            while r != PAGE_INS_HEAD {
                self.set_best_ins_ptr(r, self.last_ins_ptr(r));
                r = self.link(r);
            }
        }
        if c == AWFUL_BAD || pi <= EJECT_PENALTY {
            self.fire_up(p)?; // output the current page at the best place
            return Ok(true);
        }
        Ok(false)
    }

    /// 1008
    fn append_insertion(&mut self, p: Ptr) -> R {
        if self.page_contents == EMPTY {
            self.freeze_page_specs(INSERTS_ONLY);
        }
        let n = self.subtype(p);
        let mut r = PAGE_INS_HEAD;
        while n >= self.subtype(self.link(r)) {
            r = self.link(r);
        }
        if self.subtype(r) != n {
            // 1009
            let q = self.get_node(PAGE_INS_NODE_SIZE);
            self.set_link(q, self.link(r));
            self.set_link(r, q);
            r = q;
            self.set_subtype(r, n);
            self.set_type(r, INSERTING);
            self.ensure_vbox(n)?;
            let b = self.box_(n);
            if b == NULL {
                self.set_height(r, 0);
            } else {
                self.set_height(r, self.height(b).wrapping_add(self.depth(b)));
            }
            self.set_best_ins_ptr(r, NULL);
            let q = self.skip(n);
            let h = self.scale_insertion(n, self.height(r));
            self.page_so_far[GOAL] = self.page_so_far[GOAL]
                .wrapping_sub(h)
                .wrapping_sub(self.width(q));
            self.add_page_stretch(q);
            if self.shrink_order(q) != NORMAL && self.shrink(q) != 0 {
                self.print_err("Infinite glue shrinkage inserted from ");
                self.print_esc("skip");
                self.print_int(n);
                self.help(&[
                    "The correction glue for page breaking with insertions",
                    "must have finite shrinkability. But you may proceed,",
                    "since the offensive shrinkability has been made finite.",
                ]);
                self.error()?;
            }
        }
        if self.type_(r) == SPLIT_UP {
            self.insert_penalties = self.insert_penalties.wrapping_add(self.float_cost(p));
        } else {
            self.set_last_ins_ptr(r, p);
            // this much room is left if we shrink the maximum
            let delta = self.page_so_far[GOAL]
                .wrapping_sub(self.page_so_far[TOTAL])
                .wrapping_sub(self.page_so_far[DEPTH])
                .wrapping_add(self.page_so_far[SHRINK]);
            // this much room is needed
            let h = self.scale_insertion(n, self.height(p));
            if (h <= 0 || h <= delta)
                && self.height(p).wrapping_add(self.height(r)) <= self.dimen(n)
            {
                self.page_so_far[GOAL] = self.page_so_far[GOAL].wrapping_sub(h);
                self.set_height(r, self.height(r).wrapping_add(self.height(p)));
            } else {
                self.split_insertion(p, r, n)?;
            }
        }
        Ok(())
    }

    /// 1010: finds the best way to split the insertion `p` of class `n`, and
    /// changes the type of the page insertion node `r` to `split_up`.
    fn split_insertion(&mut self, p: Ptr, r: Ptr, n: i32) -> R {
        let mut w;
        if self.count(n) <= 0 {
            w = MAX_DIMEN;
        } else {
            w = self.page_so_far[GOAL]
                .wrapping_sub(self.page_so_far[TOTAL])
                .wrapping_sub(self.page_so_far[DEPTH]);
            if self.count(n) != 1000 {
                w = self.x_over_n(w, self.count(n)).wrapping_mul(1000);
            }
        }
        w = w.min(self.dimen(n).wrapping_sub(self.height(r)));
        let q = self.vert_break(self.ins_ptr(p), w, self.depth(p))?;
        self.set_height(r, self.height(r).wrapping_add(self.best_height_plus_depth));
        if self.tracing_pages() > 0 {
            // 1011
            self.begin_diagnostic();
            self.print_nl("% split");
            self.print_int(n);
            self.print_s(" to ");
            self.print_scaled(w);
            self.print_char(i32::from(b','));
            self.print_scaled(self.best_height_plus_depth);
            self.print_s(" p=");
            if q == NULL {
                self.print_int(EJECT_PENALTY);
            } else if self.type_(q) == PENALTY_NODE {
                self.print_int(self.penalty(q));
            } else {
                self.print_char(i32::from(b'0'));
            }
            self.end_diagnostic(false);
        }
        self.best_height_plus_depth = self.scale_insertion(n, self.best_height_plus_depth);
        self.page_so_far[GOAL] = self.page_so_far[GOAL].wrapping_sub(self.best_height_plus_depth);
        self.set_type(r, SPLIT_UP);
        self.set_broken_ptr(r, q);
        self.set_broken_ins(r, p);
        if q == NULL {
            self.insert_penalties = self.insert_penalties.wrapping_add(EJECT_PENALTY);
        } else if self.type_(q) == PENALTY_NODE {
            self.insert_penalties = self.insert_penalties.wrapping_add(self.penalty(q));
        }
        Ok(())
    }

    /// 1012
    pub fn fire_up(&mut self, c: i32) -> R {
        // 1013
        if self.type_(self.best_page_break) == PENALTY_NODE {
            self.geq_word_define(
                INT_BASE + OUTPUT_PENALTY_CODE,
                self.penalty(self.best_page_break),
            );
            self.set_penalty(self.best_page_break, INF_PENALTY);
        } else {
            self.geq_word_define(INT_BASE + OUTPUT_PENALTY_CODE, INF_PENALTY);
        }
        if self.cur_mark[BOT_MARK] != NULL {
            if self.cur_mark[TOP_MARK] != NULL {
                self.delete_token_ref(self.cur_mark[TOP_MARK]);
            }
            self.cur_mark[TOP_MARK] = self.cur_mark[BOT_MARK];
            self.add_token_ref(self.cur_mark[TOP_MARK]);
            self.delete_token_ref(self.cur_mark[FIRST_MARK]);
            self.cur_mark[FIRST_MARK] = NULL;
        }
        self.pack_page(c)?;
        if self.cur_mark[TOP_MARK] != NULL && self.cur_mark[FIRST_MARK] == NULL {
            self.cur_mark[FIRST_MARK] = self.cur_mark[TOP_MARK];
            self.add_token_ref(self.cur_mark[TOP_MARK]);
        }
        if self.output_routine() != NULL {
            if self.ship.dead_cycles >= self.max_dead_cycles() {
                // 1024
                self.print_err("Output loop---");
                self.print_int(self.ship.dead_cycles);
                self.print_s(" consecutive dead cycles");
                self.help(&[
                    "I've concluded that your \\output is awry; it never does a",
                    "\\shipout, so I'm shipping \\box255 out myself. Next time",
                    "increase \\maxdeadcycles if you want me to be more patient!",
                ]);
                self.error()?;
            } else {
                // 1025
                self.output_active = true;
                self.ship.dead_cycles += 1;
                self.push_nest()?;
                self.cur_list.mode = -VMODE;
                self.cur_list.prev_depth = IGNORE_DEPTH;
                self.cur_list.mode_line = -self.line;
                self.begin_token_list(self.output_routine(), OUTPUT_TEXT)?;
                self.new_save_level(OUTPUT_GROUP)?;
                self.normal_paragraph()?;
                return self.scan_left_brace();
            }
        }
        // 1023
        if self.link(PAGE_HEAD) != NULL {
            if self.link(CONTRIB_HEAD) == NULL {
                self.set_contrib_tail(self.page_tail);
            } else {
                self.set_link(self.page_tail, self.link(CONTRIB_HEAD));
            }
            self.set_link(CONTRIB_HEAD, self.link(PAGE_HEAD));
            self.set_link(PAGE_HEAD, NULL);
            self.page_tail = PAGE_HEAD;
        }
        self.ship_out(self.box_(255))?;
        self.set_box(255, NULL);
        Ok(())
    }

    /// 1014: puts the optimal current page into box 255, updates `first_mark`
    /// and `bot_mark`, appends insertions to their boxes, and puts the remaining
    /// nodes back on the contribution list.
    fn pack_page(&mut self, c: Ptr) -> R {
        if c == self.best_page_break {
            self.best_page_break = NULL; // `c` is not yet linked in
        }
        // 1015
        if self.box_(255) != NULL {
            self.print_err("");
            self.print_esc("box");
            self.print_s("255 is not void");
            self.help(&[
                "You shouldn't use \\box255 except in \\output routines.",
                "Proceed, and I'll discard its present contents.",
            ]);
            self.box_error(255)?;
        }
        self.insert_penalties = 0; // counts the insertions held over from here on
        let save_split_top_skip = self.split_top_skip();
        if self.holding_inserts() <= 0 {
            // 1018
            let mut r = self.link(PAGE_INS_HEAD);
            while r != PAGE_INS_HEAD {
                if self.best_ins_ptr(r) != NULL {
                    let n = self.subtype(r);
                    self.ensure_vbox(n)?;
                    if self.box_(n) == NULL {
                        let b = self.new_null_box();
                        self.set_box(n, b);
                    }
                    let mut p = self.box_(n) + LIST_OFFSET;
                    while self.link(p) != NULL {
                        p = self.link(p);
                    }
                    self.set_last_ins_ptr(r, p);
                }
                r = self.link(r);
            }
        }
        let mut q = HOLD_HEAD;
        self.set_link(q, NULL);
        let mut prev_p = PAGE_HEAD;
        let mut p = self.link(prev_p);
        while p != self.best_page_break {
            if self.type_(p) == INS_NODE {
                if self.holding_inserts() <= 0 {
                    let wait = self.place_insertion(p)?;
                    // 1022
                    self.set_link(prev_p, self.link(p));
                    self.set_link(p, NULL);
                    if wait {
                        self.set_link(q, p);
                        q = p;
                        self.insert_penalties += 1;
                    } else {
                        self.delete_glue_ref(self.split_top_ptr(p));
                        self.free_node(p, INS_NODE_SIZE);
                    }
                    p = prev_p;
                }
            } else if self.type_(p) == MARK_NODE {
                // 1016
                let mark = self.mark_ptr(p);
                if self.cur_mark[FIRST_MARK] == NULL {
                    self.cur_mark[FIRST_MARK] = mark;
                    self.add_token_ref(mark);
                }
                if self.cur_mark[BOT_MARK] != NULL {
                    self.delete_token_ref(self.cur_mark[BOT_MARK]);
                }
                self.cur_mark[BOT_MARK] = mark;
                self.add_token_ref(mark);
            }
            prev_p = p;
            p = self.link(prev_p);
        }
        self.set_equiv(GLUE_BASE + SPLIT_TOP_SKIP_CODE, save_split_top_skip);
        // 1017
        if p != NULL {
            if self.link(CONTRIB_HEAD) == NULL {
                self.set_contrib_tail(self.page_tail);
            }
            self.set_link(self.page_tail, self.link(CONTRIB_HEAD));
            self.set_link(CONTRIB_HEAD, p);
            self.set_link(prev_p, NULL);
        }
        let save_vbadness = self.vbadness();
        self.set_int_par(VBADNESS_CODE, INF_BAD);
        let save_vfuzz = self.vfuzz();
        self.set_dimen_par(VFUZZ_CODE, MAX_DIMEN); // inhibit error messages
        let page = self.vpackage(
            self.link(PAGE_HEAD),
            self.best_size,
            EXACTLY,
            self.page_max_depth,
        )?;
        self.set_box(255, page);
        self.set_int_par(VBADNESS_CODE, save_vbadness);
        self.set_dimen_par(VFUZZ_CODE, save_vfuzz);
        if self.last_glue != MAX_HALFWORD {
            self.delete_glue_ref(self.last_glue);
        }
        self.start_new_page(); // this sets `last_glue:=max_halfword`
        if q != HOLD_HEAD {
            self.set_link(PAGE_HEAD, self.link(HOLD_HEAD));
            self.page_tail = q;
        }
        // 1019
        let mut r = self.link(PAGE_INS_HEAD);
        while r != PAGE_INS_HEAD {
            let q = self.link(r);
            self.free_node(r, PAGE_INS_NODE_SIZE);
            r = q;
        }
        self.set_link(PAGE_INS_HEAD, PAGE_INS_HEAD);
        Ok(())
    }

    /// 1020: inserts the material of node `p` into its box. True if the node, or
    /// the remainder after a split, has to wait for the next page.
    fn place_insertion(&mut self, p: Ptr) -> R<bool> {
        let mut r = self.link(PAGE_INS_HEAD);
        while self.subtype(r) != self.subtype(p) {
            r = self.link(r);
        }
        if self.best_ins_ptr(r) == NULL {
            return Ok(true);
        }
        let mut wait = false;
        let mut s = self.last_ins_ptr(r);
        self.set_link(s, self.ins_ptr(p));
        if self.best_ins_ptr(r) == p {
            // 1021
            if self.type_(r) == SPLIT_UP && self.broken_ins(r) == p && self.broken_ptr(r) != NULL {
                while self.link(s) != self.broken_ptr(r) {
                    s = self.link(s);
                }
                self.set_link(s, NULL);
                self.set_equiv(GLUE_BASE + SPLIT_TOP_SKIP_CODE, self.split_top_ptr(p));
                let rest = self.prune_page_top(self.broken_ptr(r))?;
                self.set_ins_ptr(p, rest);
                if rest != NULL {
                    let b = self.vpack(rest, 0, ADDITIONAL)?;
                    self.set_height(p, self.height(b).wrapping_add(self.depth(b)));
                    self.free_node(b, BOX_NODE_SIZE);
                    wait = true;
                }
            }
            self.set_best_ins_ptr(r, NULL);
            let n = self.subtype(r);
            let old = self.box_(n);
            let list = self.list_ptr(old);
            self.free_node(old, BOX_NODE_SIZE);
            let b = self.vpack(list, 0, ADDITIONAL)?;
            self.set_box(n, b);
        } else {
            while self.link(s) != NULL {
                s = self.link(s);
            }
            self.set_last_ins_ptr(r, s);
        }
        Ok(wait)
    }

    /// 1026: resumes the page builder after an output routine has come to an end
    /// (the case `output_group` of `handle_right_brace`).
    pub fn resume_page_builder(&mut self) -> R {
        if self.cur_input.loc != NULL
            || (self.cur_input.index != OUTPUT_TEXT && self.cur_input.index != BACKED_UP)
        {
            // 1027
            self.print_err("Unbalanced output routine");
            self.help(&[
                "Your sneaky output routine has problematic {'s and/or }'s.",
                "I can't handle that very well; good luck.",
            ]);
            self.error()?;
            loop {
                self.get_token()?;
                if self.cur_input.loc == NULL {
                    break;
                }
            }
        }
        self.end_token_list()?; // conserve stack space in case more outputs are triggered
        self.end_graf()?;
        self.unsave()?;
        self.output_active = false;
        self.insert_penalties = 0;
        // 1028
        if self.box_(255) != NULL {
            self.print_err("Output routine didn't use all of ");
            self.print_esc("box");
            self.print_int(255);
            self.help(&[
                "Your \\output commands should empty \\box255,",
                "e.g., by saying `\\shipout\\box255'.",
                "Proceed; I'll discard its present contents.",
            ]);
            self.box_error(255)?;
        }
        if self.cur_list.tail != self.cur_list.head {
            // the current list goes after heldover insertions
            self.set_link(self.page_tail, self.link(self.cur_list.head));
            self.page_tail = self.cur_list.tail;
        }
        if self.link(PAGE_HEAD) != NULL {
            // and both go before heldover contributions
            if self.link(CONTRIB_HEAD) == NULL {
                self.set_contrib_tail(self.page_tail);
            }
            self.set_link(self.page_tail, self.link(CONTRIB_HEAD));
            self.set_link(CONTRIB_HEAD, self.link(PAGE_HEAD));
            self.set_link(PAGE_HEAD, NULL);
            self.page_tail = PAGE_HEAD;
        }
        self.pop_nest();
        self.build_page()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn champion_breakpoint_is_recorded() {
        let mut e = Engine::blank(Config::default(), None);
        e.set_link(PAGE_INS_HEAD, PAGE_INS_HEAD);
        e.set_int_par(VBADNESS_CODE, 1000);
        e.set_dimen_par(VSIZE_CODE, 100 * UNITY);
        e.set_dimen_par(MAX_DEPTH_CODE, 2 * UNITY);
        e.freeze_page_specs(BOX_THERE);
        assert_eq!(e.page_so_far, [100 * UNITY, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(e.page_max_depth, 2 * UNITY);
        let spec = 1000;
        e.set_stretch_order(spec, FIL);
        e.set_stretch(spec, UNITY);
        e.set_shrink(spec, 5);
        e.add_page_stretch(spec);
        assert_eq!(e.page_so_far[3], UNITY);
        assert_eq!(e.page_so_far[6], 5);
        // Infinite stretch: the cost is the penalty plus the insert penalties.
        assert_eq!(e.break_page_at(2000, INF_PENALTY), Ok(false));
        assert_eq!(e.least_page_cost, AWFUL_BAD);
        e.insert_penalties = 7;
        assert_eq!(e.break_page_at(2000, 50), Ok(false));
        assert_eq!((e.best_page_break, e.least_page_cost), (2000, 57));
        assert_eq!(e.break_page_at(2010, 60), Ok(false));
        assert_eq!(e.best_page_break, 2000);
        assert_eq!(e.break_page_at(2020, 50), Ok(false));
        assert_eq!((e.best_page_break, e.best_size), (2020, 100 * UNITY));
    }
}
