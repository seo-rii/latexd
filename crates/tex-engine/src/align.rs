//! Alignment: `\halign` and `\valign` (part 37).

use crate::constants::*;
use crate::lines::Line;
use crate::state::*;

/// 659, 665: the highest order of infinity with a nonzero total.
fn dominant_order(total: &[Scaled; 4]) -> i32 {
    if total[FILLL as usize] != 0 {
        FILLL
    } else if total[FILL as usize] != 0 {
        FILL
    } else if total[FIL as usize] != 0 {
        FIL
    } else {
        NORMAL
    }
}

/// `round(float(ratio)*x)`
fn scaled_glue(ratio: f64, x: Scaled) -> Scaled {
    (ratio * f64::from(x)).round() as i32
}

impl Engine {
    /// 772
    pub fn push_alignment(&mut self) {
        let p = self.get_node(ALIGN_STACK_NODE_SIZE);
        self.set_link(p, self.align_ptr);
        self.set_info(p, self.cur_align);
        self.set_llink(p, self.link(ALIGN_HEAD));
        self.set_rlink(p, self.cur_span);
        self.set_mem_sc(p + 2, self.cur_loop);
        self.set_mem_sc(p + 3, self.align_state);
        self.set_info(p + 4, self.cur_head);
        self.set_link(p + 4, self.cur_tail);
        self.align_ptr = p;
        self.cur_head = self.get_avail();
    }

    /// 772
    pub fn pop_alignment(&mut self) {
        // free_avail(cur_head)
        self.set_link(self.cur_head, self.avail);
        self.avail = self.cur_head;
        self.dyn_used -= 1;
        let p = self.align_ptr;
        self.cur_tail = self.link(p + 4);
        self.cur_head = self.info(p + 4);
        self.align_state = self.mem_sc(p + 3);
        self.cur_loop = self.mem_sc(p + 2);
        self.cur_span = self.rlink(p);
        self.set_link(ALIGN_HEAD, self.llink(p));
        self.cur_align = self.info(p);
        self.align_ptr = self.link(p);
        self.free_node(p, ALIGN_STACK_NODE_SIZE);
    }

    /// 782
    pub fn get_preamble_token(&mut self) -> R {
        loop {
            self.get_token()?;
            while self.cur_chr == SPAN_CODE && self.cur_cmd == TAB_MARK {
                self.get_token()?; // this token will be expanded once
                if self.cur_cmd > MAX_COMMAND {
                    self.expand()?;
                    self.get_token()?;
                }
            }
            if self.cur_cmd == ENDV {
                return self.fatal_error("(interwoven alignment preambles are not allowed)");
            }
            if self.cur_cmd == ASSIGN_GLUE && self.cur_chr == GLUE_BASE + TAB_SKIP_CODE {
                self.scan_optional_equals()?;
                self.scan_glue(GLUE_VAL)?;
                if self.global_defs() > 0 {
                    self.geq_define(GLUE_BASE + TAB_SKIP_CODE, GLUE_REF, self.cur_val);
                } else {
                    self.eq_define(GLUE_BASE + TAB_SKIP_CODE, GLUE_REF, self.cur_val)?;
                }
                continue;
            }
            return Ok(());
        }
    }

    /// 774
    pub fn init_align(&mut self) -> R {
        let save_cs_ptr = self.cur_cs;
        self.push_alignment();
        self.align_state = -1_000_000;
        // 776
        if self.cur_list.mode == MMODE
            && (self.cur_list.tail != self.cur_list.head || self.cur_list.incompleat_noad != NULL)
        {
            self.print_err("Improper ");
            self.print_esc("halign");
            self.print_s(" inside $$'s");
            self.help(&[
                "Displays can use special alignments (like \\eqalignno)",
                "only if nothing but the alignment itself is between $$'s.",
                "So I've deleted the formulas that preceded this alignment.",
            ]);
            self.error()?;
            self.flush_math()?;
        }
        self.push_nest()?;
        // 775
        if self.cur_list.mode == MMODE {
            self.cur_list.mode = -VMODE;
            self.cur_list.prev_depth = self.nest[self.nest.len() - 2].prev_depth;
        } else if self.cur_list.mode > 0 {
            self.cur_list.mode = -self.cur_list.mode;
        }
        self.scan_spec(ALIGN_GROUP, false)?;
        // 777
        self.set_link(ALIGN_HEAD, NULL);
        self.cur_align = ALIGN_HEAD;
        self.cur_loop = NULL;
        self.scanner_status = ALIGNING;
        self.warning_index = save_cs_ptr;
        self.align_state = -1_000_000;
        loop {
            // 778
            let g = self.new_param_glue(TAB_SKIP_CODE);
            self.set_link(self.cur_align, g);
            self.cur_align = g;
            if self.cur_cmd == CAR_RET {
                break;
            }
            // 779
            self.scan_u_template()?;
            let r = self.new_null_box();
            self.set_link(self.cur_align, r);
            self.cur_align = r;
            self.set_info(r, END_SPAN);
            self.set_width(r, NULL_FLAG);
            self.set_u_part(r, self.link(HOLD_HEAD));
            self.scan_v_template()?;
            self.set_v_part(self.cur_align, self.link(HOLD_HEAD));
        }
        self.scanner_status = NORMAL;
        self.new_save_level(ALIGN_GROUP)?;
        if self.every_cr() != NULL {
            self.begin_token_list(self.every_cr(), EVERY_CR_TEXT)?;
        }
        self.align_peek()
    }

    /// `link(p):=get_avail; p:=link(p); info(p):=cur_tok`
    fn store_template_token(&mut self, p: Ptr) -> Ptr {
        let q = self.get_avail();
        self.set_link(p, q);
        self.set_info(q, self.cur_tok);
        self.set_origin(q, self.cur_org);
        q
    }

    /// 783
    fn scan_u_template(&mut self) -> R {
        let mut p = HOLD_HEAD;
        self.set_link(p, NULL);
        loop {
            self.get_preamble_token()?;
            if self.cur_cmd == MAC_PARAM {
                return Ok(());
            }
            if self.cur_cmd <= CAR_RET && self.cur_cmd >= TAB_MARK && self.align_state == -1_000_000
            {
                if p == HOLD_HEAD && self.cur_loop == NULL && self.cur_cmd == TAB_MARK {
                    self.cur_loop = self.cur_align;
                } else {
                    self.print_err("Missing # inserted in alignment preamble");
                    self.help(&[
                        "There should be exactly one # between &'s, when an",
                        "\\halign or \\valign is being set up. In this case you had",
                        "none, so I've put one in; maybe that will work.",
                    ]);
                    return self.back_error();
                }
            } else if self.cur_cmd != SPACER || p != HOLD_HEAD {
                p = self.store_template_token(p);
            }
        }
    }

    /// 784
    fn scan_v_template(&mut self) -> R {
        let mut p = HOLD_HEAD;
        self.set_link(p, NULL);
        loop {
            self.get_preamble_token()?;
            if self.cur_cmd <= CAR_RET && self.cur_cmd >= TAB_MARK && self.align_state == -1_000_000
            {
                break;
            }
            if self.cur_cmd == MAC_PARAM {
                self.print_err("Only one # is allowed per tab");
                self.help(&[
                    "There should be exactly one # between &'s, when an",
                    "\\halign or \\valign is being set up. In this case you had",
                    "more than one, so I'm ignoring all but the first.",
                ]);
                self.error()?;
                continue;
            }
            p = self.store_template_token(p);
        }
        let q = self.get_avail();
        self.set_link(p, q);
        self.set_info(q, END_TEMPLATE_TOKEN);
        Ok(())
    }

    /// 406
    fn get_nonblank_x_token(&mut self) -> R {
        loop {
            self.get_x_or_protected_token()?;
            if self.cur_cmd != SPACER {
                return Ok(());
            }
        }
    }

    /// 785
    pub fn align_peek(&mut self) -> R {
        loop {
            self.align_state = 1_000_000;
            self.get_nonblank_x_token()?;
            if self.cur_cmd == NO_ALIGN {
                self.scan_left_brace()?;
                self.new_save_level(NO_ALIGN_GROUP)?;
                if self.cur_list.mode == -VMODE {
                    self.normal_paragraph()?;
                }
                return Ok(());
            } else if self.cur_cmd == RIGHT_BRACE {
                return self.fin_align();
            } else if self.cur_cmd == CAR_RET && self.cur_chr == CR_CR_CODE {
                continue; // ignore \crcr
            }
            self.init_row()?;
            return self.init_col();
        }
    }

    /// 786
    pub fn init_row(&mut self) -> R {
        self.push_nest()?;
        self.cur_list.mode = (-HMODE - VMODE) - self.cur_list.mode;
        if self.cur_list.mode == -HMODE {
            self.cur_list.space_factor = 0;
        } else {
            self.cur_list.prev_depth = 0;
        }
        let preamble = self.link(ALIGN_HEAD);
        self.append_tab_skip(self.glue_ptr(preamble));
        self.cur_align = self.link(preamble);
        self.cur_tail = self.cur_head;
        self.init_span(self.cur_align)
    }

    /// `tail_append(new_glue(q)); subtype(tail):=tab_skip_code+1`
    fn append_tab_skip(&mut self, q: Ptr) {
        let g = self.new_glue(q);
        self.tail_append(g);
        self.set_subtype(g, TAB_SKIP_CODE + 1);
    }

    /// 787
    pub fn init_span(&mut self, p: i32) -> R {
        self.push_nest()?;
        if self.cur_list.mode == -HMODE {
            self.cur_list.space_factor = 1000;
        } else {
            self.cur_list.prev_depth = self.ignored_depth();
            self.normal_paragraph()?;
        }
        self.cur_span = p;
        Ok(())
    }

    /// 788
    pub fn init_col(&mut self) -> R {
        self.set_extra_info(self.cur_align, self.cur_cmd);
        if self.cur_cmd == OMIT {
            self.align_state = 0;
            Ok(())
        } else {
            self.back_input()?;
            self.begin_token_list(self.u_part(self.cur_align), U_TEMPLATE)
        }
    }

    /// 791
    pub fn fin_col(&mut self) -> R<bool> {
        if self.cur_align == NULL {
            return self.confusion("endv");
        }
        let q = self.link(self.cur_align);
        if q == NULL {
            return self.confusion("endv");
        }
        if self.align_state < 500_000 {
            return self.fatal_error("(interwoven alignment preambles are not allowed)");
        }
        let mut p = self.link(q);
        // 792
        if p == NULL && self.extra_info(self.cur_align) < CR_CODE {
            if self.cur_loop != NULL {
                // 793
                p = self.new_null_box();
                self.set_link(q, p);
                self.set_info(p, END_SPAN);
                self.set_width(p, NULL_FLAG);
                self.cur_loop = self.link(self.cur_loop);
                // 794
                let u = self.copy_template(self.u_part(self.cur_loop));
                self.set_u_part(p, u);
                let v = self.copy_template(self.v_part(self.cur_loop));
                self.set_v_part(p, v);
                self.cur_loop = self.link(self.cur_loop);
                let g = self.new_glue(self.glue_ptr(self.cur_loop));
                self.set_link(p, g);
                self.set_subtype(g, TAB_SKIP_CODE + 1);
            } else {
                self.print_err("Extra alignment tab has been changed to ");
                self.print_esc("cr");
                self.help(&[
                    "You have given more \\span or & marks than there were",
                    "in the preamble to the \\halign or \\valign now in progress.",
                    "So I'll assume that you meant to type \\cr instead.",
                ]);
                self.set_extra_info(self.cur_align, CR_CODE);
                self.error()?;
            }
        }
        if self.extra_info(self.cur_align) != SPAN_CODE {
            self.unsave()?;
            self.new_save_level(ALIGN_GROUP)?;
            self.package_column()?;
            // 795
            self.append_tab_skip(self.glue_ptr(self.link(self.cur_align)));
            if self.extra_info(self.cur_align) >= CR_CODE {
                return Ok(true);
            }
            self.init_span(p)?;
        }
        self.align_state = 1_000_000;
        self.get_nonblank_x_token()?;
        self.cur_align = p;
        self.init_col()?;
        Ok(false)
    }

    /// 794: a copy of the token list `r`, built at `hold_head`.
    fn copy_template(&mut self, mut r: Ptr) -> Ptr {
        let mut q = HOLD_HEAD;
        while r != NULL {
            let t = self.get_avail();
            self.set_link(q, t);
            q = t;
            self.set_info(q, self.info(r));
            self.set_origin(q, self.origin(r));
            r = self.link(r);
        }
        self.set_link(q, NULL);
        self.link(HOLD_HEAD)
    }

    /// 796
    fn package_column(&mut self) -> R {
        let u;
        let w;
        if self.cur_list.mode == -HMODE {
            self.adjust_tail = self.cur_tail;
            u = self.hpack_natural(self.link(self.cur_list.head))?;
            w = self.width(u);
            self.cur_tail = self.adjust_tail;
            self.adjust_tail = NULL;
        } else {
            u = self.vpackage(self.link(self.cur_list.head), 0, ADDITIONAL, 0)?;
            w = self.height(u);
        }
        let mut n = MIN_QUARTERWORD;
        if self.cur_span != self.cur_align {
            // 798
            let mut q = self.cur_span;
            loop {
                n += 1;
                q = self.link(self.link(q));
                if q == self.cur_align {
                    break;
                }
            }
            if n > MAX_QUARTERWORD {
                return self.confusion("256 spans");
            }
            q = self.cur_span;
            while self.link(self.info(q)) < n {
                q = self.info(q);
            }
            if self.link(self.info(q)) > n {
                let s = self.get_node(SPAN_NODE_SIZE);
                self.set_info(s, self.info(q));
                self.set_link(s, n);
                self.set_info(q, s);
                self.set_width(s, w);
            } else if self.width(self.info(q)) < w {
                self.set_width(self.info(q), w);
            }
        } else if w > self.width(self.cur_align) {
            self.set_width(self.cur_align, w);
        }
        self.set_type(u, UNSET_NODE);
        self.set_span_count(u, n);
        let o = dominant_order(&self.total_stretch);
        self.set_glue_order(u, o);
        self.set_glue_stretch(u, self.total_stretch[o as usize]);
        let o = dominant_order(&self.total_shrink);
        self.set_glue_sign(u, o);
        self.set_glue_shrink(u, self.total_shrink[o as usize]);
        self.pop_nest();
        self.tail_append(u);
        Ok(())
    }

    /// 799
    pub fn fin_row(&mut self) -> R {
        let p;
        if self.cur_list.mode == -HMODE {
            p = self.hpack_natural(self.link(self.cur_list.head))?;
            self.pop_nest();
            self.append_to_vlist(p);
            if self.cur_head != self.cur_tail {
                self.set_link(self.cur_list.tail, self.link(self.cur_head));
                self.cur_list.tail = self.cur_tail;
            }
        } else {
            p = self.vpack(self.link(self.cur_list.head), 0, ADDITIONAL)?;
            self.pop_nest();
            self.tail_append(p);
            self.cur_list.space_factor = 1000;
        }
        self.set_type(p, UNSET_NODE);
        self.set_glue_stretch(p, 0);
        if self.every_cr() != NULL {
            self.begin_token_list(self.every_cr(), EVERY_CR_TEXT)?;
        }
        self.align_peek()
    }

    /// 800
    pub fn fin_align(&mut self) -> R {
        if self.cur_group != ALIGN_GROUP {
            return self.confusion("align1");
        }
        self.unsave()?; // that group was for individual entries
        if self.cur_group != ALIGN_GROUP {
            return self.confusion("align0");
        }
        self.unsave()?; // that group was for the whole alignment
        let o = if self.nest.last().is_some_and(|list| list.mode == MMODE) {
            self.display_indent()
        } else {
            0
        };
        self.compute_column_widths();
        // 804
        let preamble = self.link(ALIGN_HEAD);
        self.save_ptr -= 2;
        self.pack_begin_line = -self.cur_list.mode_line;
        let p;
        if self.cur_list.mode == -VMODE {
            let rule_save = self.overfull_rule();
            self.set_dimen_par(OVERFULL_RULE_CODE, 0); // prevent rule from being packaged
            p = self.hpack(preamble, self.saved(1), self.saved(0))?;
            self.set_dimen_par(OVERFULL_RULE_CODE, rule_save);
        } else {
            let mut q = self.link(preamble);
            loop {
                self.set_height(q, self.width(q));
                self.set_width(q, 0);
                q = self.link(self.link(q));
                if q == NULL {
                    break;
                }
            }
            p = self.vpack(preamble, self.saved(1), self.saved(0))?;
            q = self.link(preamble);
            loop {
                self.set_width(q, self.height(q));
                self.set_height(q, 0);
                q = self.link(self.link(q));
                if q == NULL {
                    break;
                }
            }
        }
        self.pack_begin_line = Line::default();
        // 805
        let mut q = self.link(self.cur_list.head);
        let mut s = self.cur_list.head;
        while q != NULL {
            if !self.is_char_node(q) {
                if self.type_(q) == UNSET_NODE {
                    self.set_unset_row(q, p, o);
                } else if self.type_(q) == RULE_NODE {
                    // 806
                    if self.width(q) == NULL_FLAG {
                        self.set_width(q, self.width(p));
                    }
                    if self.height(q) == NULL_FLAG {
                        self.set_height(q, self.height(p));
                    }
                    if self.depth(q) == NULL_FLAG {
                        self.set_depth(q, self.depth(p));
                    }
                    if o != 0 {
                        let r = self.link(q);
                        self.set_link(q, NULL);
                        q = self.hpack_natural(q)?;
                        self.set_shift_amount(q, o);
                        self.set_link(q, r);
                        self.set_link(s, q);
                    }
                }
            }
            s = q;
            q = self.link(q);
        }
        self.flush_node_list(p);
        self.pop_alignment();
        // 812
        let aux_save = self.cur_list;
        let p = self.link(self.cur_list.head);
        let q = self.cur_list.tail;
        self.pop_nest();
        if self.cur_list.mode == MMODE {
            return self.finish_display_alignment(p, q, aux_save.prev_depth);
        }
        self.cur_list.prev_depth = aux_save.prev_depth;
        self.cur_list.space_factor = aux_save.space_factor;
        self.cur_list.clang = aux_save.clang;
        self.cur_list.incompleat_noad = aux_save.incompleat_noad;
        self.set_link(self.cur_list.tail, p);
        if p != NULL {
            self.cur_list.tail = q;
        }
        if self.cur_list.mode == VMODE {
            self.build_page()?;
        }
        Ok(())
    }

    /// 801: goes through the preamble list, determines the column widths and
    /// changes the alignrecords to dummy unset boxes.
    fn compute_column_widths(&mut self) {
        let mut q = self.link(self.link(ALIGN_HEAD));
        loop {
            self.flush_list(self.u_part(q));
            self.flush_list(self.v_part(q));
            let p = self.link(self.link(q));
            if self.width(q) == NULL_FLAG {
                // 802
                self.set_width(q, 0);
                let r = self.link(q);
                let s = self.glue_ptr(r);
                if s != ZERO_GLUE {
                    self.add_glue_ref(ZERO_GLUE);
                    self.delete_glue_ref(s);
                    self.set_glue_ptr(r, ZERO_GLUE);
                }
            }
            if self.info(q) != END_SPAN {
                // 803
                let t = self
                    .width(q)
                    .wrapping_add(self.width(self.glue_ptr(self.link(q))));
                let mut r = self.info(q);
                let mut s = END_SPAN;
                self.set_info(s, p);
                let mut n = MIN_QUARTERWORD + 1;
                loop {
                    self.set_width(r, self.width(r).wrapping_sub(t));
                    let u = self.info(r);
                    while self.link(r) > n {
                        s = self.info(s);
                        n = self.link(self.info(s)) + 1;
                    }
                    if self.link(r) < n {
                        self.set_info(r, self.info(s));
                        self.set_info(s, r);
                        self.set_link(r, self.link(r) - 1);
                        s = r;
                    } else {
                        if self.width(r) > self.width(self.info(s)) {
                            self.set_width(self.info(s), self.width(r));
                        }
                        self.free_node(r, SPAN_NODE_SIZE);
                    }
                    r = u;
                    if r == END_SPAN {
                        break;
                    }
                }
            }
            self.set_type(q, UNSET_NODE);
            self.set_span_count(q, MIN_QUARTERWORD);
            self.set_height(q, 0);
            self.set_depth(q, 0);
            self.set_glue_order(q, NORMAL);
            self.set_glue_sign(q, NORMAL);
            self.set_glue_stretch(q, 0);
            self.set_glue_shrink(q, 0);
            q = p;
            if q == NULL {
                break;
            }
        }
    }

    /// 807: sets the unset box `q` and the unset boxes in it like the prototype
    /// `p`, shifted by `o`.
    fn set_unset_row(&mut self, q: Ptr, p: Ptr, o: Scaled) {
        let horizontal = self.cur_list.mode == -VMODE;
        if horizontal {
            self.set_type(q, HLIST_NODE);
            self.set_width(q, self.width(p));
            if self.nest.last().is_some_and(|list| list.mode == MMODE) {
                self.set_subtype(q, DISPLAY_BOX);
            }
        } else {
            self.set_type(q, VLIST_NODE);
            self.set_height(q, self.height(p));
        }
        self.set_glue_order(q, self.glue_order(p));
        self.set_glue_sign(q, self.glue_sign(p));
        self.set_glue_set(q, self.glue_set(p));
        self.set_shift_amount(q, o);
        let mut r = self.link(self.list_ptr(q));
        let mut s = self.link(self.list_ptr(p));
        loop {
            // 808
            let mut n = self.span_count(r);
            let mut t = self.width(s);
            let w = t;
            let mut u = HOLD_HEAD;
            while n > MIN_QUARTERWORD {
                n -= 1;
                // 809
                s = self.link(s);
                let v = self.glue_ptr(s);
                let g = self.new_glue(v);
                self.set_link(u, g);
                u = g;
                self.set_subtype(u, TAB_SKIP_CODE + 1);
                t = t.wrapping_add(self.width(v));
                if self.glue_sign(p) == STRETCHING {
                    if self.stretch_order(v) == self.glue_order(p) {
                        t = t.wrapping_add(scaled_glue(self.glue_set(p), self.stretch(v)));
                    }
                } else if self.glue_sign(p) == SHRINKING
                    && self.shrink_order(v) == self.glue_order(p)
                {
                    t = t.wrapping_sub(scaled_glue(self.glue_set(p), self.shrink(v)));
                }
                s = self.link(s);
                let b = self.new_null_box();
                self.set_link(u, b);
                u = b;
                t = t.wrapping_add(self.width(s));
                if horizontal {
                    self.set_width(u, self.width(s));
                } else {
                    self.set_type(u, VLIST_NODE);
                    self.set_height(u, self.width(s));
                }
            }
            if horizontal {
                // 810
                self.set_height(r, self.height(q));
                self.set_depth(r, self.depth(q));
                self.set_unset_glue(r, t, self.width(r));
                self.set_width(r, w);
                self.set_type(r, HLIST_NODE);
                self.set_subtype(r, 0); // it was the span count
            } else {
                // 811
                self.set_width(r, self.width(q));
                self.set_unset_glue(r, t, self.height(r));
                self.set_height(r, w);
                self.set_type(r, VLIST_NODE);
                self.set_subtype(r, 0);
            }
            self.set_shift_amount(r, 0);
            if u != HOLD_HEAD {
                // append blank boxes to account for spanned nodes
                self.set_link(u, self.link(r));
                self.set_link(r, self.link(HOLD_HEAD));
                r = u;
            }
            r = self.link(self.link(r));
            s = self.link(self.link(s));
            if r == NULL {
                break;
            }
        }
    }

    /// 810, 811: glue setting of the unset box `r`, whose natural size is `size`
    /// and whose final size is `t`.
    fn set_unset_glue(&mut self, r: Ptr, t: Scaled, size: Scaled) {
        if t == size {
            self.set_glue_sign(r, NORMAL);
            self.set_glue_order(r, NORMAL);
            self.set_glue_set(r, 0.0);
        } else if t > size {
            self.set_glue_sign(r, STRETCHING);
            let stretch = self.glue_stretch(r);
            if stretch == 0 {
                self.set_glue_set(r, 0.0);
            } else {
                self.set_glue_set(r, f64::from(t.wrapping_sub(size)) / f64::from(stretch));
            }
        } else {
            self.set_glue_order(r, self.glue_sign(r));
            self.set_glue_sign(r, SHRINKING);
            let shrink = self.glue_shrink(r);
            if shrink == 0 {
                self.set_glue_set(r, 0.0);
            } else if self.glue_order(r) == NORMAL && size.wrapping_sub(t) > shrink {
                self.set_glue_set(r, 1.0);
            } else {
                self.set_glue_set(r, f64::from(size.wrapping_sub(t)) / f64::from(shrink));
            }
        }
    }

    /// 1206: puts the finished alignment, the list from `p` to `q`, into a display.
    fn finish_display_alignment(&mut self, p: Ptr, q: Ptr, prev_depth: Scaled) -> R {
        self.do_assignments()?;
        if self.cur_cmd != MATH_SHIFT {
            // 1207
            self.print_err("Missing $$ inserted");
            self.help(&[
                "Displays can use special alignments (like \\eqalignno)",
                "only if nothing but the alignment itself is between $$'s.",
            ]);
            self.back_error()?;
        } else {
            // 1197
            self.get_x_token()?;
            if self.cur_cmd != MATH_SHIFT {
                self.print_err("Display math should end with $$");
                self.help(&[
                    "The `$' that I just saw supposedly matches a previous `$$'.",
                    "So I shall assume that you typed `$$' both times.",
                ]);
                self.back_error()?;
            }
        }
        self.pop_nest();
        let b = self.new_penalty(self.pre_display_penalty());
        self.tail_append(b);
        let b = self.new_param_glue(ABOVE_DISPLAY_SKIP_CODE);
        self.tail_append(b);
        self.set_link(self.cur_list.tail, p);
        if p != NULL {
            self.cur_list.tail = q;
        }
        let b = self.new_penalty(self.post_display_penalty());
        self.tail_append(b);
        let b = self.new_param_glue(BELOW_DISPLAY_SKIP_CODE);
        self.tail_append(b);
        self.cur_list.prev_depth = prev_depth;
        self.resume_after_display()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_order_wins() {
        assert_eq!(dominant_order(&[5, 0, 0, 0]), NORMAL);
        assert_eq!(dominant_order(&[0, 1, 0, 0]), FIL);
        assert_eq!(dominant_order(&[9, 1, -1, 0]), FILL);
        assert_eq!(dominant_order(&[9, 1, 1, 2]), FILLL);
    }

    #[test]
    fn glue_products_are_rounded_away_from_zero() {
        assert_eq!(scaled_glue(0.5, 3), 2);
        assert_eq!(scaled_glue(0.5, -3), -2);
        assert_eq!(scaled_glue(1e30, 1), i32::MAX);
    }

    #[test]
    fn cells_get_the_width_of_the_prototype() {
        let mut e = Engine::blank(Config::default(), None);
        e.cur_list.mode = -VMODE;
        // Prototype box 100 with tabskip 200, column 210 of width 50, tabskip 220.
        // Row 300 with tabskip 400, cell 410 of natural width 40, tabskip 420.
        for (list, glue) in [(100, 200), (300, 400)] {
            e.set_list_ptr(list, glue);
            e.set_link(glue, glue + 10);
            e.set_link(glue + 10, glue + 20);
        }
        e.set_width(100, 80);
        e.set_glue_sign(100, STRETCHING);
        e.set_glue_set(100, 0.25);
        e.set_width(210, 50);
        e.set_type(300, UNSET_NODE);
        e.set_height(300, 7);
        e.set_depth(300, 2);
        e.set_type(410, UNSET_NODE);
        e.set_width(410, 40);
        e.set_glue_order(410, FIL);
        e.set_glue_stretch(410, 20);
        e.set_unset_row(300, 100, 9);
        assert_eq!((e.type_(300), e.width(300)), (HLIST_NODE, 80));
        assert_eq!((e.shift_amount(300), e.glue_set(300)), (9, 0.25));
        assert_eq!((e.type_(410), e.width(410)), (HLIST_NODE, 50));
        assert_eq!((e.height(410), e.depth(410)), (7, 2));
        assert_eq!((e.glue_sign(410), e.glue_order(410)), (STRETCHING, FIL));
        assert_eq!(e.glue_set(410), 0.5);
        // A cell that is too wide shrinks at most to its limit.
        e.set_glue_sign(410, NORMAL);
        e.set_glue_shrink(410, 4);
        e.set_unset_glue(410, 40, 50);
        assert_eq!((e.glue_sign(410), e.glue_set(410)), (SHRINKING, 1.0));
    }
}
