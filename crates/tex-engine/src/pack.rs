//! Packaging (part 33): lists become boxes with a glue setting.

use crate::constants::*;
use crate::state::*;
use crate::texxet::Segments;

/// Sums of stretch or shrink, indexed by the order of infinity (section 646).
type GlueTotals = [Scaled; 4];

// 659, 665
#[inline]
fn highest_order(totals: &GlueTotals) -> i32 {
    if totals[FILLL as usize] != 0 {
        FILLL
    } else if totals[FILL as usize] != 0 {
        FILL
    } else if totals[FIL as usize] != 0 {
        FIL
    } else {
        NORMAL
    }
}

#[inline(always)]
fn add_glue(totals: &mut GlueTotals, order: i32, amount: Scaled) {
    let total = &mut totals[order as usize];
    *total = total.wrapping_add(amount);
}

impl Engine {
    /// 645
    pub fn scan_spec(&mut self, c: i32, three_codes: bool) -> R {
        let s = if three_codes { self.saved(0) } else { 0 };
        let spec_code = if self.scan_keyword("to")? {
            self.scan_normal_dimen()?;
            EXACTLY
        } else if self.scan_keyword("spread")? {
            self.scan_normal_dimen()?;
            ADDITIONAL
        } else {
            self.cur_val = 0;
            ADDITIONAL
        };
        if three_codes {
            self.set_saved(0, s);
            self.save_ptr += 1;
        }
        self.set_saved(0, spec_code);
        self.set_saved(1, self.cur_val);
        self.save_ptr += 2;
        self.new_save_level(c)?;
        self.scan_left_brace()
    }

    /// 649
    pub fn hpack(&mut self, p: i32, w: i32, m: i32) -> R<i32> {
        let mut p = p;
        self.last_badness = 0;
        let r = self.get_node(BOX_NODE_SIZE);
        self.set_type(r, HLIST_NODE);
        self.set_subtype(r, MIN_QUARTERWORD);
        self.set_shift_amount(r, 0);
        let mut q = r + LIST_OFFSET;
        self.set_link(q, p);
        let mut h = 0;
        // 650
        let mut d = 0;
        let mut x: Scaled = 0;
        let mut total_stretch: GlueTotals = [0; 4];
        let mut total_shrink: GlueTotals = [0; 4];
        let mut segments = self.directions_enabled().then(Segments::default);
        while p != NULL {
            // 651
            let word = self.mem.get(p);
            if self.is_char_node(p) {
                self.add_char(word, &mut h, &mut d, &mut x);
                p = word.rh();
                continue;
            }
            #[cfg(feature = "opentype")]
            let word = if word.b0() == WHATSIT_NODE && word.b1() == crate::nativeword::NATIVE_WORD {
                self.join_native_word(p)?;
                self.mem.get(p) // Joining can change both the width and the link.
            } else {
                word
            };
            match word.b0() {
                HLIST_NODE | VLIST_NODE | RULE_NODE | UNSET_NODE => {
                    // 653
                    x = x.wrapping_add(self.width(p));
                    let s = if word.b0() >= RULE_NODE {
                        0
                    } else {
                        self.shift_amount(p)
                    };
                    h = h.max(self.height(p).wrapping_sub(s));
                    d = d.max(self.depth(p).wrapping_add(s));
                }
                INS_NODE | MARK_NODE | ADJUST_NODE => {
                    if self.adjust_tail != NULL {
                        // 655
                        while self.link(q) != p {
                            q = self.link(q);
                        }
                        let next = word.rh();
                        if word.b0() == ADJUST_NODE {
                            self.set_link(self.adjust_tail, self.adjust_ptr(p));
                            while self.link(self.adjust_tail) != NULL {
                                self.adjust_tail = self.link(self.adjust_tail);
                            }
                            self.free_node(p, SMALL_NODE_SIZE);
                        } else {
                            self.set_link(self.adjust_tail, p);
                            self.adjust_tail = p;
                        }
                        self.set_link(q, next);
                        p = next;
                        continue;
                    }
                }
                GLUE_NODE => {
                    // 656
                    let glue = self.glue_ptr(p);
                    let spec = self.mem.get(glue);
                    x = x.wrapping_add(self.width(glue));
                    add_glue(&mut total_stretch, spec.b0(), self.stretch(glue));
                    add_glue(&mut total_shrink, spec.b1(), self.shrink(glue));
                    if word.b1() >= A_LEADERS {
                        let leader = self.leader_ptr(p);
                        h = h.max(self.height(leader));
                        d = d.max(self.depth(leader));
                    }
                }
                KERN_NODE => x = x.wrapping_add(self.width(p)),
                MATH_NODE => {
                    x = x.wrapping_add(self.width(p));
                    if let Some(segments) = &mut segments {
                        self.check_segment(p, segments);
                    }
                }
                LIGATURE_NODE => {
                    // 652: the character word of the node counts like a character.
                    self.add_char(self.mem.get(self.lig_char(p)), &mut h, &mut d, &mut x);
                }
                // 1360: images, forms and native words have a size.
                WHATSIT_NODE if self.is_sized_whatsit(p) => {
                    x = x.wrapping_add(self.width(p));
                    h = h.max(self.height(p));
                    d = d.max(self.depth(p));
                }
                _ => {}
            }
            p = word.rh();
        }
        if self.adjust_tail != NULL {
            self.set_link(self.adjust_tail, NULL);
        }
        self.set_height(r, h);
        self.set_depth(r, d);
        self.total_stretch = total_stretch;
        self.total_shrink = total_shrink;

        // 657
        let width = if m == ADDITIONAL {
            x.wrapping_add(w)
        } else {
            w
        };
        self.set_width(r, width);
        let x = width.wrapping_sub(x);
        if self.set_glue(r, x) && self.report_hbox(r, q, x) {
            // 663
            self.finish_hbox_report(r);
        }
        if let Some(segments) = segments
            && self.finish_segments(r, segments)
        {
            self.finish_hbox_report(r);
        }
        Ok(r)
    }

    // 654
    #[inline(always)]
    fn add_char(&self, word: Word, h: &mut Scaled, d: &mut Scaled, x: &mut Scaled) {
        let font = self.fnt(word.b0());
        let i = self.font_info.get(font.char_base + word.b1());
        let hd = i.b1();
        *x = x.wrapping_add(self.font_info.get(font.width_base + i.b0()).int());
        *h = (*h).max(self.font_info.get(font.height_base + hd / 16).int());
        *d = (*d).max(self.font_info.get(font.depth_base + hd % 16).int());
    }

    // 657, 658, 664 and 672, 673, 676: the glue setting of box `r` for the excess
    // `x`. True if the finite glue has to be checked for bad boxes.
    fn set_glue(&mut self, r: Ptr, x: Scaled) -> bool {
        if x == 0 {
            self.set_glue_sign(r, NORMAL);
            self.set_glue_order(r, NORMAL);
            self.set_glue_set(r, 0.0);
            return false;
        }
        let (sign, totals, excess) = if x > 0 {
            (STRETCHING, &self.total_stretch, f64::from(x))
        } else {
            (SHRINKING, &self.total_shrink, -f64::from(x))
        };
        let o = highest_order(totals);
        let total = totals[o as usize];
        self.set_glue_order(r, o);
        if total != 0 {
            self.set_glue_sign(r, sign);
            self.set_glue_set(r, excess / f64::from(total));
        } else {
            self.set_glue_sign(r, NORMAL);
            self.set_glue_set(r, 0.0);
        }
        o == NORMAL && self.list_ptr(r) != NULL
    }

    // 658, 664: reports an underfull, loose, tight or overfull hbox if it is
    // sufficiently bad. True for `goto common_ending`.
    fn report_hbox(&mut self, r: Ptr, q: Ptr, x: Scaled) -> bool {
        if x > 0 {
            // 660
            self.last_badness = self.badness(x, self.total_stretch[NORMAL as usize]);
            if self.last_badness > self.hbadness() {
                self.print_ln();
                if self.last_badness > 100 {
                    self.print_nl("Underfull");
                } else {
                    self.print_nl("Loose");
                }
                self.print_s(" \\hbox (badness ");
                self.print_int(self.last_badness);
                return true;
            }
            return false;
        }
        let shrink = self.total_shrink[NORMAL as usize];
        let missing = x.wrapping_neg();
        if shrink < missing {
            self.last_badness = 1000000;
            self.set_glue_set(r, 1.0);
            // 666
            let excess = missing.wrapping_sub(shrink);
            if excess > self.hfuzz() || self.hbadness() < 100 {
                if self.overfull_rule() > 0 && excess > self.hfuzz() {
                    let mut q = q;
                    while self.link(q) != NULL {
                        q = self.link(q);
                    }
                    let rule = self.new_rule();
                    self.set_link(q, rule);
                    self.set_width(rule, self.overfull_rule());
                }
                self.print_ln();
                self.print_nl("Overfull \\hbox (");
                self.print_scaled(excess);
                self.print_s("pt too wide");
                return true;
            }
        } else {
            // 667
            self.last_badness = self.badness(missing, shrink);
            if self.last_badness > self.hbadness() {
                self.print_ln();
                self.print_nl("Tight \\hbox (badness ");
                self.print_int(self.last_badness);
                return true;
            }
        }
        false
    }

    // 663
    fn finish_hbox_report(&mut self, r: Ptr) {
        if self.output_active {
            self.print_s(") has occurred while \\output is active");
        } else {
            if self.pack_begin_line.number != 0 {
                if self.pack_begin_line.number > 0 {
                    self.print_s(") in paragraph at lines ");
                } else {
                    self.print_s(") in alignment at lines ");
                }
                self.print_line(self.pack_begin_line);
                self.print_s("--");
            } else {
                self.print_s(") detected at line ");
            }
            let line = self.current_line();
            self.print_line(line);
        }
        self.print_ln();
        self.font_in_short_display = NULL_FONT;
        self.short_display(self.list_ptr(r));
        self.print_ln();
        self.begin_diagnostic();
        self.show_box(r);
        self.end_diagnostic(true);
    }

    /// 668
    pub fn vpackage(&mut self, p: i32, h: i32, m: i32, l: i32) -> R<i32> {
        let mut p = p;
        self.last_badness = 0;
        let r = self.get_node(BOX_NODE_SIZE);
        self.set_type(r, VLIST_NODE);
        self.set_subtype(r, MIN_QUARTERWORD);
        self.set_shift_amount(r, 0);
        self.set_list_ptr(r, p);
        let mut w = 0;
        // 650
        let mut d: Scaled = 0;
        let mut x: Scaled = 0;
        let mut total_stretch: GlueTotals = [0; 4];
        let mut total_shrink: GlueTotals = [0; 4];
        while p != NULL {
            // 669
            if self.is_char_node(p) {
                return self.confusion("vpack");
            }
            let word = self.mem.get(p);
            match word.b0() {
                HLIST_NODE | VLIST_NODE | RULE_NODE | UNSET_NODE => {
                    // 670
                    x = x.wrapping_add(d).wrapping_add(self.height(p));
                    d = self.depth(p);
                    let s = if word.b0() >= RULE_NODE {
                        0
                    } else {
                        self.shift_amount(p)
                    };
                    w = w.max(self.width(p).wrapping_add(s));
                }
                GLUE_NODE => {
                    // 671
                    let glue = self.glue_ptr(p);
                    let spec = self.mem.get(glue);
                    x = x.wrapping_add(d).wrapping_add(self.width(glue));
                    d = 0;
                    add_glue(&mut total_stretch, spec.b0(), self.stretch(glue));
                    add_glue(&mut total_shrink, spec.b1(), self.shrink(glue));
                    if word.b1() >= A_LEADERS {
                        w = w.max(self.width(self.leader_ptr(p)));
                    }
                }
                KERN_NODE => {
                    x = x.wrapping_add(d).wrapping_add(self.width(p));
                    d = 0;
                }
                // 1359: only images and forms have a size.
                WHATSIT_NODE if self.is_sized_whatsit(p) => {
                    x = x.wrapping_add(d).wrapping_add(self.height(p));
                    d = self.depth(p);
                    w = w.max(self.width(p));
                }
                _ => {}
            }
            p = word.rh();
        }
        self.total_stretch = total_stretch;
        self.total_shrink = total_shrink;
        self.set_width(r, w);
        if d > l {
            x = x.wrapping_add(d).wrapping_sub(l);
            self.set_depth(r, l);
        } else {
            self.set_depth(r, d);
        }

        // 672
        let height = if m == ADDITIONAL {
            x.wrapping_add(h)
        } else {
            h
        };
        self.set_height(r, height);
        let x = height.wrapping_sub(x);
        if self.set_glue(r, x) && self.report_vbox(r, x) {
            // 675
            self.finish_vbox_report(r);
        }
        Ok(r)
    }

    // 673, 676: like `report_hbox`.
    fn report_vbox(&mut self, r: Ptr, x: Scaled) -> bool {
        if x > 0 {
            // 674
            self.last_badness = self.badness(x, self.total_stretch[NORMAL as usize]);
            if self.last_badness > self.vbadness() {
                self.print_ln();
                if self.last_badness > 100 {
                    self.print_nl("Underfull");
                } else {
                    self.print_nl("Loose");
                }
                self.print_s(" \\vbox (badness ");
                self.print_int(self.last_badness);
                return true;
            }
            return false;
        }
        let shrink = self.total_shrink[NORMAL as usize];
        let missing = x.wrapping_neg();
        if shrink < missing {
            self.last_badness = 1000000;
            self.set_glue_set(r, 1.0);
            // 677
            let excess = missing.wrapping_sub(shrink);
            if excess > self.vfuzz() || self.vbadness() < 100 {
                self.print_ln();
                self.print_nl("Overfull \\vbox (");
                self.print_scaled(excess);
                self.print_s("pt too high");
                return true;
            }
        } else {
            // 678
            self.last_badness = self.badness(missing, shrink);
            if self.last_badness > self.vbadness() {
                self.print_ln();
                self.print_nl("Tight \\vbox (badness ");
                self.print_int(self.last_badness);
                return true;
            }
        }
        false
    }

    // 675
    fn finish_vbox_report(&mut self, r: Ptr) {
        if self.output_active {
            self.print_s(") has occurred while \\output is active");
        } else {
            if self.pack_begin_line.number != 0 {
                self.print_s(") in alignment at lines ");
                self.print_line(self.pack_begin_line);
                self.print_s("--");
            } else {
                self.print_s(") detected at line ");
            }
            let line = self.current_line();
            self.print_line(line);
            self.print_ln();
        }
        self.begin_diagnostic();
        self.show_box(r);
        self.end_diagnostic(true);
    }

    /// 679
    pub fn append_to_vlist(&mut self, b: i32) {
        if self.cur_list.prev_depth > self.ignored_depth() {
            let d = self
                .width(self.baseline_skip())
                .wrapping_sub(self.cur_list.prev_depth)
                .wrapping_sub(self.height(b));
            let p = if d < self.line_skip_limit() {
                self.new_param_glue(LINE_SKIP_CODE)
            } else {
                let p = self.new_skip_param(BASELINE_SKIP_CODE);
                self.set_width(self.temp_ptr, d);
                p
            };
            self.tail_append(p);
        }
        self.tail_append(b);
        self.cur_list.prev_depth = self.depth(b);
    }

    /// 668: unconstrained depth.
    pub fn vpack(&mut self, p: i32, h: i32, m: i32) -> R<i32> {
        self.vpackage(p, h, m, MAX_DIMEN)
    }

    /// 644: `hpack(p, natural)`
    pub fn hpack_natural(&mut self, p: i32) -> R<i32> {
        self.hpack(p, 0, ADDITIONAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_order_with_a_nonzero_total_wins() {
        assert_eq!(highest_order(&[5, 0, 0, 0]), NORMAL);
        assert_eq!(highest_order(&[5, -1, 0, 0]), FIL);
        assert_eq!(highest_order(&[5, 1, 0, 2]), FILLL);
        let mut totals = [0; 4];
        add_glue(&mut totals, FIL, 7);
        add_glue(&mut totals, FIL, -7);
        assert_eq!(highest_order(&totals), NORMAL);
    }

    #[test]
    fn the_glue_setting_uses_only_the_highest_order() {
        let mut e = Engine::blank(Config::default(), None);
        let r = 100;
        e.total_stretch = [3, 0, 8, 0];
        assert!(!e.set_glue(r, 4));
        assert_eq!((e.glue_sign(r), e.glue_order(r)), (STRETCHING, FILL));
        assert_eq!(e.glue_set(r), 0.5);

        // Finite glue in an empty box is not checked.
        e.total_shrink = [2, 0, 0, 0];
        assert!(!e.set_glue(r, -3));
        assert_eq!((e.glue_sign(r), e.glue_order(r)), (SHRINKING, NORMAL));
        assert_eq!(e.glue_set(r), 1.5);
        e.set_list_ptr(r, 50);
        assert!(e.set_glue(r, -3));

        e.total_shrink = [0; 4];
        assert!(e.set_glue(r, -3));
        assert_eq!((e.glue_sign(r), e.glue_set(r)), (NORMAL, 0.0));
    }
}
