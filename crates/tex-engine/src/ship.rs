//! Shipping pages out (parts 31 and 32): the DVI file, its movement
//! optimization, and the output of boxes, rules and leaders.

use crate::constants::*;
use crate::extcodes::{PDF_SNAP_Y_COMP_NODE, PDF_SNAP_Y_NODE};
use crate::pdfext::is_pdf_node;
use crate::pdfship::OuterBox;
use crate::state::*;
use crate::texxet::{LEFT_LEADERS, RIGHT_LEADERS, RIGHT_VBOX, SegmentProblems};

/// Bound for glue values before rounding (section 625).
const BILLION: f64 = 1_000_000_000.0;

/// Variables of part 32 (sections 592 to 616). The sizes of the current rule and
/// the leader quantities `lq` and `lr` are local variables here.
#[derive(Clone, Default)]
pub struct ShipState {
    pub total_pages: i32,
    pub max_v: Scaled,
    pub max_h: Scaled,
    pub max_push: i32,
    pub last_bop: i32,
    pub dead_cycles: i32,
    pub doing_leaders: bool,
    /// The complete DVI file so far; `dvi_offset + dvi_ptr` is its length.
    pub dvi: Vec<u8>,
    /// State of the output buffer of the original program (section 595). The bytes
    /// before `dvi_gone` can no longer be changed. The limit counts from the
    /// start of the file. All three are set when the preamble is written.
    dvi_offset: i32,
    dvi_limit: i32,
    dvi_gone: i32,
    pub down_ptr: Ptr,
    pub right_ptr: Ptr,
    pub dvi_h: Scaled,
    pub dvi_v: Scaled,
    pub cur_h: Scaled,
    pub cur_v: Scaled,
    pub dvi_f: i32,
    pub cur_s: i32,
    /// Unpaired direction commands on the current page.
    pub(crate) problems: SegmentProblems,
    /// The same for the leader boxes of which no copy is on the page yet.
    pub(crate) leader_problems: Vec<(Ptr, SegmentProblems)>,
}

impl ShipState {
    /// Number of the next byte of the file.
    #[inline(always)]
    fn dvi_len(&self) -> i32 {
        self.dvi.len() as i32
    }
}

impl Engine {
    /// 598
    #[inline(always)]
    pub(crate) fn dvi_out(&mut self, b: i32) {
        self.ship.dvi.push(b as u8);
        if self.ship.dvi_len() == self.ship.dvi_limit {
            self.dvi_swap();
        }
    }

    // 598: only the bookkeeping; the bytes stay in memory.
    fn dvi_swap(&mut self) {
        let half_buf = self.config.dvi_buf_size / 2;
        if self.ship.dvi_limit == self.ship.dvi_offset + self.config.dvi_buf_size {
            self.ship.dvi_offset += self.config.dvi_buf_size;
        }
        self.ship.dvi_limit += half_buf;
        self.ship.dvi_gone += half_buf;
    }

    /// 600
    pub fn dvi_four(&mut self, x: i32) {
        for b in x.to_be_bytes() {
            self.dvi_out(i32::from(b));
        }
    }

    /// 601
    pub fn dvi_pop(&mut self, l: i32) {
        if l == self.ship.dvi_len() && self.ship.dvi_len() > self.ship.dvi_offset {
            self.ship.dvi.pop();
        } else {
            self.dvi_out(POP);
        }
    }

    /// 602: fonts above 256 need the two-byte form, as in TeX Live.
    pub fn dvi_font_def(&mut self, f: i32) {
        #[cfg(feature = "opentype")]
        if let Some(font) = self.fnt(f).native.clone() {
            self.xdv_font_def(f, &font);
            return;
        }
        let number = f - FONT_BASE - 1;
        if number < 256 {
            self.dvi_out(FNT_DEF1);
        } else {
            self.dvi_out(FNT_DEF1 + 1);
            self.dvi_out(number / 256);
        }
        self.dvi_out(number % 256);
        let font = self.fnt(f);
        let (check, size, dsize) = (font.check, font.size, font.dsize);
        let (area, name) = (font.area, font.name);
        self.dvi_out(check.b0());
        self.dvi_out(check.b1());
        self.dvi_out(check.b2());
        self.dvi_out(check.b3());
        self.dvi_four(size);
        self.dvi_four(dsize);
        self.dvi_out(self.str_length(area));
        self.dvi_out(self.str_length(name));
        // 603
        for s in [area, name] {
            for k in self.str_start.get(s)..self.str_start.get(s + 1) {
                self.dvi_out(i32::from(self.str_pool.get(k)));
            }
        }
    }

    // 605
    #[inline(always)]
    fn location(&self, p: Ptr) -> i32 {
        self.mem_sc(p + 2)
    }

    /// 607
    pub fn movement(&mut self, w: i32, o: i32) {
        let mut w = w;
        let mut q = self.get_node(MOVEMENT_NODE_SIZE);
        self.set_width(q, w);
        self.set_mem_sc(q + 2, self.ship.dvi_len());
        if o == DOWN1 {
            self.set_link(q, self.ship.down_ptr);
            self.ship.down_ptr = q;
        } else {
            self.set_link(q, self.ship.right_ptr);
            self.ship.right_ptr = q;
        }

        // 611
        let mut p = self.link(q);
        let mut mstate = NONE_SEEN;
        let mut found = false;
        while p != NULL {
            let info = self.info(p);
            if self.width(p) == w {
                // 612
                match (mstate, info) {
                    (NONE_SEEN | Z_SEEN, YZ_OK | Y_OK) => {
                        found = self.change_buffered(p, Y1 - DOWN1, Y_HERE);
                        break;
                    }
                    (NONE_SEEN, Z_OK) | (Y_SEEN, YZ_OK | Z_OK) => {
                        found = self.change_buffered(p, Z1 - DOWN1, Z_HERE);
                        break;
                    }
                    (NONE_SEEN, Y_HERE | Z_HERE) | (Y_SEEN, Z_HERE) | (Z_SEEN, Y_HERE) => {
                        found = true;
                        break;
                    }
                    _ => {}
                }
            } else {
                match (mstate, info) {
                    (NONE_SEEN, Y_HERE) => mstate = Y_SEEN,
                    (NONE_SEEN, Z_HERE) => mstate = Z_SEEN,
                    (Y_SEEN, Z_HERE) | (Z_SEEN, Y_HERE) => break,
                    _ => {}
                }
            }
            p = self.link(p);
        }

        if found {
            // 609
            let info = self.info(p);
            self.set_info(q, info);
            // The option that the commands between `p` and `q` lose.
            let (lost, kept) = if info == Y_HERE {
                self.dvi_out(o + Y0 - DOWN1);
                (Y_OK, Z_OK)
            } else {
                self.dvi_out(o + Z0 - DOWN1);
                (Z_OK, Y_OK)
            };
            while self.link(q) != p {
                q = self.link(q);
                let info = self.info(q);
                if info == YZ_OK {
                    self.set_info(q, kept);
                } else if info == lost {
                    self.set_info(q, D_FIXED);
                }
            }
            return;
        }

        // 610
        self.set_info(q, YZ_OK);
        let size = w.unsigned_abs();
        if size >= 0o40000000 {
            self.dvi_out(o + 3);
            self.dvi_four(w);
            return;
        }
        if size >= 0o100000 {
            self.dvi_out(o + 2);
            if w < 0 {
                w += 0o100000000;
            }
            self.dvi_out(w / 0o200000);
            w %= 0o200000;
            self.dvi_out(w / 0o400);
        } else if size >= 0o200 {
            self.dvi_out(o + 1);
            if w < 0 {
                w += 0o200000;
            }
            self.dvi_out(w / 0o400);
        } else {
            self.dvi_out(o);
            if w < 0 {
                w += 0o400;
            }
        }
        self.dvi_out(w % 0o400);
    }

    // 612 to 614: turns the command of node `p` into a `y` or `z` command, unless
    // it has left the buffer.
    fn change_buffered(&mut self, p: Ptr, delta: i32, here: i32) -> bool {
        let k = self.location(p);
        if k < self.ship.dvi_gone {
            return false;
        }
        self.ship.dvi[k as usize] += delta as u8;
        self.set_info(p, here);
        true
    }

    /// 615
    pub fn prune_movements(&mut self, l: i32) -> R {
        while self.ship.down_ptr != NULL {
            let p = self.ship.down_ptr;
            if self.location(p) < l {
                break;
            }
            self.ship.down_ptr = self.link(p);
            self.free_node(p, MOVEMENT_NODE_SIZE);
        }
        while self.ship.right_ptr != NULL {
            let p = self.ship.right_ptr;
            if self.location(p) < l {
                break;
            }
            self.ship.right_ptr = self.link(p);
            self.free_node(p, MOVEMENT_NODE_SIZE);
        }
        Ok(())
    }

    // 616
    pub(crate) fn synch_h(&mut self) {
        let (cur_h, dvi_h) = (self.ship.cur_h, self.ship.dvi_h);
        if cur_h != dvi_h {
            if !self.pdf.shipping {
                self.movement(cur_h.wrapping_sub(dvi_h), RIGHT1);
            }
            self.ship.dvi_h = cur_h;
        }
    }

    pub(crate) fn synch_v(&mut self) {
        let (cur_v, dvi_v) = (self.ship.cur_v, self.ship.dvi_v);
        if cur_v != dvi_v {
            if !self.pdf.shipping {
                self.movement(cur_v.wrapping_sub(dvi_v), DOWN1);
            }
            self.ship.dvi_v = cur_v;
        }
    }

    #[inline(always)]
    fn move_h(&mut self, w: Scaled) {
        self.ship.cur_h = self.ship.cur_h.wrapping_add(w);
    }

    #[inline(always)]
    fn move_v(&mut self, h: Scaled) {
        self.ship.cur_v = self.ship.cur_v.wrapping_add(h);
    }

    // The common beginning of 619 and 629; returns `save_loc`.
    fn begin_box_out(&mut self) -> i32 {
        self.ship.cur_s += 1;
        if self.pdf.shipping {
            if self.pdf.special.link.is_some() {
                self.link_enters_box();
            }
            return 0;
        }
        if self.ship.cur_s > 0 {
            self.dvi_out(PUSH);
        }
        if self.ship.cur_s > self.ship.max_push {
            self.ship.max_push = self.ship.cur_s;
        }
        self.ship.dvi_len()
    }

    // The common end of 619 and 629.
    fn end_box_out(&mut self, save_loc: i32) -> R {
        if self.pdf.shipping {
            if self.pdf.special.link.is_some() {
                self.link_leaves_box();
            }
            self.ship.cur_s -= 1;
            return Ok(());
        }
        self.prune_movements(save_loc)?;
        if self.ship.cur_s > 0 {
            self.dvi_pop(save_loc);
        }
        self.ship.cur_s -= 1;
        Ok(())
    }

    // Outputs the box `p` with its reference point at `(cur_h, cur_v)`.
    pub(crate) fn box_out(&mut self, p: Ptr) -> R {
        self.temp_ptr = p;
        if self.type_(p) == VLIST_NODE {
            self.vlist_out()
        } else {
            self.hlist_out()
        }
    }

    // 628, 637
    fn leader_box_out(&mut self, leader_box: Ptr) -> R {
        if !self.ship.leader_problems.is_empty() {
            self.count_leader_problems(leader_box);
        }
        let outer_doing_leaders = self.ship.doing_leaders;
        self.ship.doing_leaders = true;
        self.box_out(leader_box)?;
        self.ship.doing_leaders = outer_doing_leaders;
        Ok(())
    }

    // 625, 634: updates the glue seen so far (`cur_glue`) and its rounded product
    // with the glue ratio (`cur_g`) for the glue specification `g`.
    #[inline]
    pub(crate) fn advance_glue(
        &self,
        this_box: Ptr,
        g: Ptr,
        cur_glue: &mut f64,
        cur_g: &mut Scaled,
    ) {
        let g_order = self.glue_order(this_box);
        match self.glue_sign(this_box) {
            NORMAL => return,
            STRETCHING => {
                if self.stretch_order(g) != g_order {
                    return;
                }
                *cur_glue += f64::from(self.stretch(g));
            }
            _ => {
                if self.shrink_order(g) != g_order {
                    return;
                }
                *cur_glue -= f64::from(self.shrink(g));
            }
        }
        let glue_temp = self.glue_set(this_box) * *cur_glue;
        *cur_g = glue_temp.clamp(-BILLION, BILLION).round() as i32;
    }

    // 620
    #[inline(always)]
    fn char_out(&mut self, f: i32, c: i32, p: Ptr) -> R {
        if self.pdf.shipping {
            if !self.fnt(f).used && !self.follows_dvipdfmx() {
                self.use_pdf_font(f);
            }
            let (h, v) = (self.ship.cur_h, self.ship.cur_v);
            if self.pdf.interword_spaces {
                self.interword_space(f, h, v)?;
            }
            let origin = self.origin(p);
            self.pdf.page.push_char(f, c as u8, h, v, origin);
        } else {
            if f != self.ship.dvi_f {
                self.change_dvi_font(f);
            }
            if c >= 128 {
                self.dvi_out(SET1);
            }
            self.dvi_out(c);
        }
        self.move_h(self.char_width(f, self.char_info(f, c)));
        Ok(())
    }

    // 621: with the two-byte form for fonts above 256.
    fn change_dvi_font(&mut self, f: i32) {
        if !self.fnt(f).used {
            self.dvi_font_def(f);
            self.fnt_mut(f).used = true;
        }
        let number = f - FONT_BASE - 1;
        if number < 64 {
            self.dvi_out(number + FNT_NUM_0);
        } else if number < 256 {
            self.dvi_out(FNT1);
            self.dvi_out(number);
        } else {
            self.dvi_out(FNT1 + 1);
            self.dvi_out(number / 256);
            self.dvi_out(number % 256);
        }
        self.ship.dvi_f = f;
    }

    /// A native word advances along a line. A piece of a vertical math
    /// construction has zero horizontal advance and is placed by the vlist.
    #[cfg(feature = "opentype")]
    fn native_out(&mut self, p: Ptr) -> R {
        let Some(word) = self.native_word(p).cloned() else {
            return self.confusion("native word");
        };
        #[cfg(feature = "luatex")]
        if self.config.program == Program::LuaTex && !self.pdf.shipping {
            // Ordinary DVI has no native glyph opcode. Don't finalize the
            // partially written page as if its missing text were intentional.
            self.ship.dvi.clear();
            self.ship.total_pages = 0;
            self.ship.cur_s = -1;
            self.normalize_selector()?;
            self.print_err("LuaTeX OpenType fonts require PDF output (\\outputmode=1)");
            self.help(&[]);
            return self.succumb(None);
        }
        if self.pdf.shipping {
            use crate::pdf::page::{PageOp, PlacedWord};
            let Some(font) = self.fnt(word.font).native.clone() else {
                return self.confusion("native font");
            };
            let actual_text = self.generate_actual_text() > 0;
            self.pdf.page.ops.push(PageOp::Native(PlacedWord {
                h: self.ship.cur_h,
                v: self.ship.cur_v,
                word,
                font,
                actual_text,
            }));
            self.ship.dvi_v = self.ship.cur_v;
        } else {
            self.synch_h();
            self.synch_v();
            if word.font != self.ship.dvi_f {
                if self
                    .fnt(word.font)
                    .native
                    .as_ref()
                    .is_some_and(|f| f.path.len() > 255)
                {
                    return self.overflow("XDV font path length", 255);
                }
                self.change_dvi_font(word.font);
            }
            self.xdv_glyphs(self.width(p), &word)?;
        }
        self.move_h(self.width(p));
        self.ship.dvi_h = self.ship.cur_h;
        Ok(())
    }

    /// 619
    pub fn hlist_out(&mut self) -> R {
        let mut cur_g = 0;
        let mut cur_glue = 0.0;
        let this_box = self.temp_ptr;
        let mut p = self.list_ptr(this_box);
        let save_loc = self.begin_box_out();
        let base_line = self.ship.cur_v;
        #[cfg(feature = "opentype")]
        let mut base_line = base_line;
        let left_edge = self.ship.cur_h;
        let outer = OuterBox {
            node: this_box,
            left_edge,
            base_line,
        };
        if !self.pdf.open_links.is_empty() {
            self.continue_links(outer);
        }
        while p != NULL {
            // 620
            if self.is_char_node(p) {
                self.synch_h();
                self.synch_v();
                while self.is_char_node(p) {
                    let word = self.mem.get(p);
                    self.char_out(word.b0(), word.b1(), p)?;
                    p = word.rh();
                }
                self.ship.dvi_h = self.ship.cur_h;
                continue;
            }
            // 622
            match self.type_(p) {
                HLIST_NODE | VLIST_NODE => {
                    // 623
                    if self.list_ptr(p) == NULL {
                        self.move_h(self.width(p));
                    } else {
                        let save_h = self.ship.dvi_h;
                        let save_v = self.ship.dvi_v;
                        self.ship.cur_v = base_line.wrapping_add(self.shift_amount(p));
                        let edge = self.ship.cur_h;
                        self.box_out(p)?;
                        self.ship.dvi_h = save_h;
                        self.ship.dvi_v = save_v;
                        self.ship.cur_h = edge.wrapping_add(self.width(p));
                        self.ship.cur_v = base_line;
                    }
                }
                RULE_NODE => {
                    let rule_wd = self.width(p);
                    self.hlist_rule(p, this_box, base_line, rule_wd);
                    self.move_h(rule_wd);
                }
                #[cfg(feature = "opentype")]
                WHATSIT_NODE if self.subtype(p) == crate::nativeword::NATIVE_WORD => {
                    self.native_out(p)?;
                }
                #[cfg(feature = "opentype")]
                WHATSIT_NODE
                    if matches!(
                        self.subtype(p),
                        crate::xetexcodes::XETEX_PIC_FILE | crate::xetexcodes::XETEX_PDF_FILE
                    ) =>
                {
                    // XeTeX restores the DVI position after a picture in an
                    // hlist, as after a box in 623. The driver sees the move
                    // *again* on the next synchronization. For absolute PDF
                    // coordinates that move belongs to the rest of this list.
                    let (h, v) = (self.ship.dvi_h, self.ship.dvi_v);
                    self.place_object(p, base_line);
                    if self.pdf.shipping {
                        self.move_h(self.ship.cur_h.wrapping_sub(h));
                        self.move_v(self.ship.cur_v.wrapping_sub(v));
                        base_line = self.ship.cur_v;
                    } else {
                        (self.ship.dvi_h, self.ship.dvi_v) = (h, v);
                    }
                    self.move_h(self.width(p));
                }
                // 1367
                WHATSIT_NODE if is_pdf_node(self.subtype(p)) => {
                    if self.is_sized_whatsit(p) {
                        let lower_edge = base_line.wrapping_add(self.depth(p));
                        self.place_object(p, lower_edge);
                        self.move_h(self.width(p));
                    } else {
                        self.pdf_node_out(p, outer)?;
                    }
                }
                WHATSIT_NODE => self.out_what(p)?,
                GLUE_NODE => {
                    // 625
                    let g = self.glue_ptr(p);
                    let mut rule_wd = self.width(g).wrapping_sub(cur_g);
                    self.advance_glue(this_box, g, &mut cur_glue, &mut cur_g);
                    rule_wd = rule_wd.wrapping_add(cur_g);
                    let done = self.subtype(p) >= A_LEADERS
                        && self.hlist_leaders(p, this_box, base_line, left_edge, rule_wd)?;
                    if !done {
                        self.move_h(rule_wd);
                    }
                }
                KERN_NODE | MATH_NODE => self.move_h(self.width(p)),
                LIGATURE_NODE => {
                    // 652: the character word of the node is output like a character.
                    self.synch_h();
                    self.synch_v();
                    let word = self.mem.get(self.lig_char(p));
                    self.char_out(word.b0(), word.b1(), p)?;
                    self.ship.dvi_h = self.ship.cur_h;
                }
                _ => {}
            }
            p = self.link(p);
        }
        self.end_box_out(save_loc)
    }

    // 624: the rule node `rule`, set with the width `rule_wd`.
    fn hlist_rule(&mut self, rule: Ptr, this_box: Ptr, base_line: Scaled, rule_wd: Scaled) {
        let (mut rule_ht, mut rule_dp) = (self.height(rule), self.depth(rule));
        if rule_ht == NULL_FLAG {
            rule_ht = self.height(this_box);
        }
        if rule_dp == NULL_FLAG {
            rule_dp = self.depth(this_box);
        }
        rule_ht = rule_ht.wrapping_add(rule_dp);
        if rule_ht > 0 && rule_wd > 0 {
            if self.pdf.shipping {
                let lower_edge = base_line.wrapping_add(rule_dp);
                let origin = self.origin(rule);
                self.place_rule(self.ship.cur_h, lower_edge, rule_wd, rule_ht, origin);
                #[cfg(feature = "opentype")]
                if self.config.program == Program::XeTex {
                    self.ship.dvi_h = self.ship.cur_h.wrapping_add(rule_wd);
                    self.ship.dvi_v = lower_edge;
                }
                return;
            }
            self.synch_h();
            self.ship.cur_v = base_line.wrapping_add(rule_dp);
            self.synch_v();
            self.dvi_out(SET_RULE);
            self.dvi_four(rule_ht);
            self.dvi_four(rule_wd);
            self.ship.cur_v = base_line;
            self.ship.dvi_h = self.ship.dvi_h.wrapping_add(rule_wd);
        }
    }

    // 626: true for `goto next_p`, false for `goto move_past`.
    fn hlist_leaders(
        &mut self,
        p: Ptr,
        this_box: Ptr,
        base_line: Scaled,
        left_edge: Scaled,
        mut rule_wd: Scaled,
    ) -> R<bool> {
        let leader_box = self.leader_ptr(p);
        if self.type_(leader_box) == RULE_NODE {
            self.hlist_rule(leader_box, this_box, base_line, rule_wd);
            return Ok(false);
        }
        let leader_wd = self.width(leader_box);
        if leader_wd <= 0 || rule_wd <= 0 {
            return Ok(false);
        }
        let end = self.ship.cur_h.wrapping_add(rule_wd);
        rule_wd = rule_wd.wrapping_add(10);
        let mut edge = end.wrapping_add(10);
        let mut lx = 0;
        // 627
        if matches!(self.subtype(p), LEFT_LEADERS | RIGHT_LEADERS) {
            let glue = self.glue_ptr(p);
            self.move_h(self.stretch(glue));
            lx = self.shrink(glue);
            if self.subtype(p) == RIGHT_LEADERS {
                // The allowance is on the other side.
                edge = end;
            }
        } else if self.subtype(p) == A_LEADERS {
            let save_h = self.ship.cur_h;
            let copies = save_h.wrapping_sub(left_edge) / leader_wd;
            self.ship.cur_h = left_edge.wrapping_add(leader_wd.wrapping_mul(copies));
            if self.ship.cur_h < save_h {
                self.move_h(leader_wd);
            }
        } else {
            let lq = rule_wd / leader_wd;
            let lr = rule_wd % leader_wd;
            if self.subtype(p) == C_LEADERS {
                self.move_h(lr / 2);
            } else {
                lx = lr / (lq + 1);
                self.move_h((lr - (lq - 1) * lx) / 2);
            }
        }
        while i64::from(self.ship.cur_h) + i64::from(leader_wd) <= i64::from(edge) {
            // 628
            self.ship.cur_v = base_line.wrapping_add(self.shift_amount(leader_box));
            self.synch_v();
            let save_v = self.ship.dvi_v;
            self.synch_h();
            let save_h = self.ship.dvi_h;
            self.leader_box_out(leader_box)?;
            self.ship.dvi_v = save_v;
            self.ship.dvi_h = save_h;
            self.ship.cur_v = base_line;
            self.ship.cur_h = save_h.saturating_add(leader_wd).saturating_add(lx);
        }
        self.ship.cur_h = end;
        Ok(true)
    }

    /// 629
    pub fn vlist_out(&mut self) -> R {
        let mut cur_g = 0;
        let mut cur_glue = 0.0;
        let mut next_snap = None;
        let this_box = self.temp_ptr;
        let mut p = self.list_ptr(this_box);
        let save_loc = self.begin_box_out();
        let left_edge = self.ship.cur_h;
        self.ship.cur_v = self.ship.cur_v.wrapping_sub(self.height(this_box));
        let top_edge = self.ship.cur_v;
        let outer = OuterBox {
            node: this_box,
            left_edge,
            base_line: top_edge.wrapping_add(self.height(this_box)),
        };
        if self.pdf.shipping {
            self.continue_thread(outer);
        }
        while p != NULL {
            // 630
            if self.is_char_node(p) {
                return self.confusion("vlistout");
            }
            // 631
            match self.type_(p) {
                HLIST_NODE | VLIST_NODE => {
                    // 632
                    self.move_v(self.height(p));
                    if self.list_ptr(p) == NULL {
                        self.move_v(self.depth(p));
                    } else {
                        self.synch_v();
                        let save_h = self.ship.dvi_h;
                        let save_v = self.ship.dvi_v;
                        self.ship.cur_h = left_edge.wrapping_add(self.shift_amount(p));
                        self.box_out(p)?;
                        self.ship.dvi_h = save_h;
                        self.ship.dvi_v = save_v;
                        self.ship.cur_v = save_v.wrapping_add(self.depth(p));
                        self.ship.cur_h = left_edge;
                    }
                }
                RULE_NODE => {
                    let rule_ht = self.height(p).wrapping_add(self.depth(p));
                    self.vlist_rule(p, this_box, rule_ht);
                }
                #[cfg(feature = "opentype")]
                WHATSIT_NODE if self.subtype(p) == crate::nativeword::NATIVE_WORD => {
                    self.move_v(self.height(p));
                    self.native_out(p)?;
                    self.move_v(self.depth(p));
                    self.ship.cur_h = left_edge;
                }
                WHATSIT_NODE
                    if self.pdf.shipping
                        && matches!(self.subtype(p), PDF_SNAP_Y_NODE | PDF_SNAP_Y_COMP_NODE) =>
                {
                    self.snap_vertical(p, this_box, cur_glue, cur_g, &mut next_snap);
                }
                // 1366
                WHATSIT_NODE => {
                    let from_right = self.subtype(this_box) == RIGHT_VBOX;
                    if is_pdf_node(self.subtype(p)) && self.is_sized_whatsit(p) {
                        self.move_v(self.height(p).wrapping_add(self.depth(p)));
                        if from_right {
                            self.move_h(self.width(this_box).wrapping_sub(self.width(p)));
                        }
                        self.place_object(p, self.ship.cur_v);
                    } else {
                        if from_right {
                            self.move_h(self.width(this_box));
                        }
                        if is_pdf_node(self.subtype(p)) {
                            self.pdf_node_out(p, outer)?;
                        } else {
                            self.out_what(p)?;
                        }
                    }
                    self.ship.cur_h = left_edge;
                }
                GLUE_NODE => {
                    // 634
                    let g = self.glue_ptr(p);
                    let mut rule_ht = self.width(g).wrapping_sub(cur_g);
                    self.advance_glue(this_box, g, &mut cur_glue, &mut cur_g);
                    rule_ht = rule_ht.wrapping_add(cur_g);
                    let done = self.subtype(p) >= A_LEADERS
                        && self.vlist_leaders(p, this_box, left_edge, top_edge, rule_ht)?;
                    if !done {
                        self.move_v(rule_ht);
                    }
                }
                KERN_NODE => self.move_v(self.width(p)),
                _ => {}
            }
            p = self.link(p);
        }
        self.end_box_out(save_loc)
    }

    // 633: the rule node `rule`, set with the total height `rule_ht`.
    fn vlist_rule(&mut self, rule: Ptr, this_box: Ptr, rule_ht: Scaled) {
        let mut rule_wd = self.width(rule);
        if rule_wd == NULL_FLAG {
            rule_wd = self.width(this_box);
        }
        self.move_v(rule_ht);
        if rule_ht > 0 && rule_wd > 0 {
            let left_edge = self.ship.cur_h;
            if self.subtype(this_box) == RIGHT_VBOX {
                self.move_h(self.width(this_box).wrapping_sub(rule_wd));
            }
            if self.pdf.shipping {
                let (h, v) = (self.ship.cur_h, self.ship.cur_v);
                let origin = self.origin(rule);
                self.place_rule(h, v, rule_wd, rule_ht, origin);
                self.ship.cur_h = left_edge;
                return;
            }
            self.synch_h();
            self.synch_v();
            self.dvi_out(PUT_RULE);
            self.dvi_four(rule_ht);
            self.dvi_four(rule_wd);
            self.ship.cur_h = left_edge;
        }
    }

    // 635: true for `goto next_p`, false for `goto move_past`.
    fn vlist_leaders(
        &mut self,
        p: Ptr,
        this_box: Ptr,
        left_edge: Scaled,
        top_edge: Scaled,
        mut rule_ht: Scaled,
    ) -> R<bool> {
        let leader_box = self.leader_ptr(p);
        if self.type_(leader_box) == RULE_NODE {
            self.vlist_rule(leader_box, this_box, rule_ht);
            return Ok(true);
        }
        let leader_ht = self.height(leader_box).wrapping_add(self.depth(leader_box));
        if leader_ht <= 0 || rule_ht <= 0 {
            return Ok(false);
        }
        rule_ht = rule_ht.wrapping_add(10);
        let edge = self.ship.cur_v.wrapping_add(rule_ht);
        let mut lx = 0;
        // 636
        if self.subtype(p) == A_LEADERS {
            let save_v = self.ship.cur_v;
            let copies = save_v.wrapping_sub(top_edge) / leader_ht;
            self.ship.cur_v = top_edge.wrapping_add(leader_ht.wrapping_mul(copies));
            if self.ship.cur_v < save_v {
                self.move_v(leader_ht);
            }
        } else {
            let lq = rule_ht / leader_ht;
            let lr = rule_ht % leader_ht;
            if self.subtype(p) == C_LEADERS {
                self.move_v(lr / 2);
            } else {
                lx = lr / (lq + 1);
                self.move_v((lr - (lq - 1) * lx) / 2);
            }
        }
        while i64::from(self.ship.cur_v) + i64::from(leader_ht) <= i64::from(edge) {
            // 637
            self.ship.cur_h = left_edge.wrapping_add(self.shift_amount(leader_box));
            let box_edge = self.ship.cur_h;
            if self.subtype(this_box) == RIGHT_VBOX {
                self.move_h(self.width(leader_box));
            }
            self.synch_h();
            self.ship.cur_h = box_edge;
            let save_h = self.ship.dvi_h;
            self.move_v(self.height(leader_box));
            self.synch_v();
            let save_v = self.ship.dvi_v;
            self.leader_box_out(leader_box)?;
            self.ship.dvi_v = save_v;
            self.ship.dvi_h = save_h;
            self.ship.cur_h = left_edge;
            self.ship.cur_v = save_v
                .wrapping_sub(self.height(leader_box))
                .saturating_add(leader_ht)
                .saturating_add(lx);
        }
        self.ship.cur_v = edge.wrapping_sub(10);
        Ok(true)
    }

    /// 638
    pub fn ship_out(&mut self, p: i32) -> R {
        self.output_is_pdf()?;
        self.check_draft_mode()?;
        if self.tracing_output() > 0 {
            self.print_nl("");
            self.print_ln();
            self.print_s("Completed box being shipped out");
        }
        self.begin_pdf_file()?;
        #[cfg(feature = "luatex")]
        let show_start = !self.lua_callback(crate::luatex::START_PAGE_NUMBER)?;
        #[cfg(not(feature = "luatex"))]
        let show_start = true;
        if show_start {
            if self.term_offset > self.config.max_print_line - 9 {
                self.print_ln();
            } else if self.term_offset > 0 || self.file_offset > 0 {
                self.print_char(i32::from(b' '));
            }
            self.print_char(i32::from(b'['));
            let mut j = 9;
            while self.count(j) == 0 && j > 0 {
                j -= 1;
            }
            for k in 0..=j {
                self.print_int(self.count(k));
                if k < j {
                    self.print_char(i32::from(b'.'));
                }
            }
            if self.tracing_output() > 0 {
                self.print_char(i32::from(b']'));
            }
        }
        if self.tracing_output() > 0 {
            self.begin_diagnostic();
            self.show_box(p);
            self.end_diagnostic(true);
        }
        self.ship_box(p)?;
        #[cfg(feature = "luatex")]
        let show_stop = {
            if self.pdf.fixed_output == Some(true) {
                self.lua_callback(crate::luatex::FINISH_PDFPAGE)?;
            }
            !self.lua_callback(crate::luatex::STOP_PAGE_NUMBER)?
        };
        #[cfg(not(feature = "luatex"))]
        let show_stop = true;
        if show_stop && self.tracing_output() <= 0 {
            self.print_char(i32::from(b']'));
        }
        self.ship.dead_cycles = 0;
        // 639
        if self.tracing_stats() > 1 {
            self.print_nl("Memory usage before: ");
            self.print_int(self.var_used);
            self.print_char(i32::from(b'&'));
            self.print_int(self.dyn_used);
            self.print_char(i32::from(b';'));
        }
        self.flush_node_list(p);
        if self.tracing_stats() > 1 {
            self.print_s(" after: ");
            self.print_int(self.var_used);
            self.print_char(i32::from(b'&'));
            self.print_int(self.dyn_used);
            self.print_s("; still untouched: ");
            self.print_int(HI_BASE - self.lo_mem_max - 1);
            self.print_ln();
        }
        Ok(())
    }

    // 640
    fn ship_box(&mut self, p: Ptr) -> R {
        // 641
        let height_plus_depth = self.height(p).wrapping_add(self.depth(p));
        let page_height = height_plus_depth.wrapping_add(self.v_offset());
        let page_width = self.width(p).wrapping_add(self.h_offset());
        if self.height(p) > MAX_DIMEN
            || self.depth(p) > MAX_DIMEN
            || page_height > MAX_DIMEN
            || page_width > MAX_DIMEN
        {
            self.print_err("Huge page cannot be shipped out");
            self.help(&[
                "The page just created is more than 18 feet tall or",
                "more than 18 feet wide, so I suspect something went wrong.",
            ]);
            self.error()?;
            if self.tracing_output() <= 0 {
                self.begin_diagnostic();
                self.print_nl("The following box has been deleted:");
                self.show_box(p);
                self.end_diagnostic(true);
            }
            return Ok(());
        }
        if self.pdf.fixed_output == Some(true) {
            self.check_pdf_version()?;
            return self.ship_page(p);
        }
        self.begin_dvi_page(p);
        if page_height > self.ship.max_v {
            self.ship.max_v = page_height;
        }
        if page_width > self.ship.max_h {
            self.ship.max_h = page_width;
        }

        // 617
        self.ship.dvi_h = 0;
        self.ship.dvi_v = 0;
        self.ship.cur_h = self.h_offset();
        self.ship.dvi_f = NULL_FONT;
        self.ensure_dvi_open()?;
        if self.ship.total_pages == 0 {
            self.dvi_preamble()?;
        }

        let page_loc = self.ship.dvi_len();
        self.dvi_out(BOP);
        for k in 0..=9 {
            self.dvi_four(self.count(k));
        }
        self.dvi_four(self.ship.last_bop);
        self.ship.last_bop = page_loc;
        if self.config.program == Program::XeTex {
            self.page_size_out();
        }
        self.ship.cur_v = self.height(p).wrapping_add(self.v_offset());
        self.page_out(p)?;
        self.dvi_out(EOP);
        self.ship.total_pages += 1;
        self.ship.cur_s = -1;
        Ok(())
    }

    /// The size of the paper for the program that makes PDF from an XDV file.
    fn page_size_out(&mut self) {
        let (width, height) = (self.pdf_page_width(), self.pdf_page_height());
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        self.print_s("pdf:pagesize ");
        if width > 0 && height > 0 {
            self.print_s("width ");
            self.print_scaled(width);
            self.print_s("pt height ");
            self.print_scaled(height);
            self.print_s("pt");
        } else {
            self.print_s("default");
        }
        self.selector = old_setting;
        self.dvi_out(XXX1);
        self.dvi_out(self.cur_length());
        self.dvi_out_cur_string();
    }

    // 532: opening an output file cannot fail.
    fn ensure_dvi_open(&mut self) -> R {
        if self.output_file_name == 0 {
            if self.job_name == 0 {
                self.open_log_file()?;
            }
            self.pack_job_name(if self.config.program == Program::XeTex {
                ".xdv"
            } else {
                ".dvi"
            });
            // 525
            self.output_file_name = if self.cur_length() > 0 {
                i32::from(b'?')
            } else {
                for k in 0..self.name_of_file.len() {
                    self.append_byte(self.name_of_file.as_bytes()[k]);
                }
                self.make_string()
            };
        }
        Ok(())
    }

    // 617
    fn dvi_preamble(&mut self) -> R {
        // 596
        self.ship.dvi_offset = 0;
        self.ship.dvi_limit = self.config.dvi_buf_size;
        self.ship.dvi_gone = 0;

        self.dvi_out(PRE);
        self.dvi_out(if self.config.program == Program::XeTex {
            XDV_ID_BYTE
        } else {
            ID_BYTE
        });
        self.dvi_four(25400000);
        self.dvi_four(473628672);
        self.prepare_mag()?;
        self.dvi_four(self.mag());
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        self.print_s(match self.config.program {
            Program::PdfTex => " TeX output ",
            Program::XeTex => " XeTeX output ",
            #[cfg(feature = "luatex")]
            Program::LuaTex => " LuaTeX output ",
        });
        self.print_int(self.year());
        self.print_char(i32::from(b'.'));
        self.print_two(self.month());
        self.print_char(i32::from(b'.'));
        self.print_two(self.day());
        self.print_char(i32::from(b':'));
        self.print_two(self.time() / 60);
        self.print_two(self.time() % 60);
        self.selector = old_setting;
        self.dvi_out(self.cur_length());
        self.dvi_out_cur_string();
        Ok(())
    }

    // Outputs the string that is being built, and erases it.
    pub(crate) fn dvi_out_cur_string(&mut self) {
        let start = self.str_start.get(self.str_ptr);
        for k in start..self.pool_ptr {
            self.dvi_out(i32::from(self.str_pool.get(k)));
        }
        self.pool_ptr = start;
    }

    /// 642: finishes the DVI file with the postamble.
    pub fn close_output(&mut self) {
        if self.pdf.fixed_output.unwrap_or_else(|| {
            self.config.extended && !self.follows_dvipdfmx() && self.pdf_output() > 0
        }) {
            return self.close_pdf();
        }
        while self.ship.cur_s > -1 {
            if self.ship.cur_s > 0 {
                self.dvi_out(POP);
            } else {
                self.dvi_out(EOP);
                self.ship.total_pages += 1;
            }
            self.ship.cur_s -= 1;
        }
        if self.ship.total_pages == 0 {
            self.print_nl("No pages of output.");
            return;
        }
        self.dvi_out(POST);
        self.dvi_four(self.ship.last_bop);
        self.ship.last_bop = self.ship.dvi_len() - 5;
        self.dvi_four(25400000);
        self.dvi_four(473628672);
        // The job ends here in any case, so a second fatal error does not matter.
        let _ = self.prepare_mag();
        self.dvi_four(self.mag());
        self.dvi_four(self.ship.max_v);
        self.dvi_four(self.ship.max_h);
        self.dvi_out(self.ship.max_push / 256);
        self.dvi_out(self.ship.max_push % 256);
        self.dvi_out((self.ship.total_pages / 256) % 256);
        self.dvi_out(self.ship.total_pages % 256);
        // 643
        for f in (FONT_BASE + 1..=self.font_ptr).rev() {
            if self.fnt(f).used {
                self.dvi_font_def(f);
            }
        }
        self.dvi_out(POST_POST);
        self.dvi_four(self.ship.last_bop);
        self.dvi_out(if self.config.program == Program::XeTex {
            XDV_ID_BYTE
        } else {
            ID_BYTE
        });
        let dvi_ptr = self.ship.dvi_len() - self.ship.dvi_offset;
        for _ in 0..4 + (self.config.dvi_buf_size - dvi_ptr).rem_euclid(4) {
            self.dvi_out(223);
        }
        self.print_nl("Output written on ");
        self.slow_print(self.output_file_name);
        self.print_s(" (");
        self.print_int(self.ship.total_pages);
        self.print_s(" page");
        if self.ship.total_pages != 1 {
            self.print_char(i32::from(b's'));
        }
        self.print_s(", ");
        self.print_int(self.ship.dvi_len());
        self.print_s(" bytes).");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(dvi_buf_size: i32) -> Box<Engine> {
        let config = Config {
            dvi_buf_size,
            ..Config::default()
        };
        let mut e = Engine::blank(config, None);
        e.ship.dvi_limit = dvi_buf_size;
        e
    }

    #[test]
    fn bytes_leave_the_buffer_by_halves() {
        let mut e = engine(16);
        let mut gone = Vec::new();
        for _ in 0..41 {
            e.dvi_out(NOP);
            gone.push(e.ship.dvi_gone);
        }
        for (k, gone) in gone.into_iter().enumerate() {
            let length = k as i32 + 1;
            let expected = if length < 16 { 0 } else { (length / 8 - 1) * 8 };
            assert_eq!(gone, expected, "after {length} bytes");
        }
    }

    #[test]
    fn an_empty_push_is_taken_back_only_inside_the_buffer() {
        let mut e = engine(16);
        e.dvi_out(PUSH);
        e.dvi_pop(1);
        assert!(e.ship.dvi.is_empty());
        for _ in 0..15 {
            e.dvi_out(NOP);
        }
        e.dvi_out(PUSH);
        e.dvi_pop(16);
        assert_eq!(e.ship.dvi[15..], [PUSH as u8, POP as u8]);
        e.dvi_out(PUSH);
        e.dvi_pop(18);
        assert_eq!(e.ship.dvi.len(), 17);
    }

    #[test]
    fn numbers_are_big_endian() {
        let mut e = engine(800);
        e.dvi_four(-1);
        e.dvi_four(25400000);
        assert_eq!(e.ship.dvi, [255, 255, 255, 255, 1, 131, 146, 192]);
    }
}
