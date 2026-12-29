//! Small helpers of math mode: constructors for noads, access to the math font
//! parameters, delimiters of variable size and conversion of `mu` units.

use crate::constants::*;
use crate::state::*;

impl Engine {
    // 686
    pub fn new_noad(&mut self) -> Ptr {
        let p = self.get_node(NOAD_SIZE);
        self.set_type(p, ORD_NOAD);
        self.set_subtype(p, NORMAL);
        self.clear_field(self.nucleus(p));
        self.clear_field(self.subscr(p));
        self.clear_field(self.supscr(p));
        p
    }

    /// `mem[p].hh:=empty_field` or `mem[p].qqqq:=null_delimiter` (685): both are
    /// a word of zeros here.
    pub(crate) fn clear_field(&mut self, p: Ptr) {
        self.mem.set(p, Word::ZERO);
        self.set_origin(p, 0);
    }

    // 688
    pub fn new_style(&mut self, s: i32) -> Ptr {
        let p = self.get_node(STYLE_NODE_SIZE);
        self.set_type(p, STYLE_NODE);
        self.set_subtype(p, s);
        self.set_width(p, 0);
        self.set_depth(p, 0);
        p
    }

    // 689
    pub fn new_choice(&mut self) -> Ptr {
        let p = self.get_node(STYLE_NODE_SIZE);
        self.set_type(p, CHOICE_NODE);
        self.set_subtype(p, 0);
        self.set_display_mlist(p, NULL);
        self.set_text_mlist(p, NULL);
        self.set_script_mlist(p, NULL);
        self.set_script_script_mlist(p, NULL);
        p
    }

    // 699
    pub fn print_size(&mut self, s: i32) {
        if s == TEXT_SIZE {
            self.print_esc("textfont");
        } else if s == SCRIPT_SIZE {
            self.print_esc("scriptfont");
        } else {
            self.print_esc("scriptscriptfont");
        }
    }

    // 700
    /// Parameter `n` of the symbol font (family 2) of the given size.
    fn mathsy(&self, n: i32, size: i32) -> Scaled {
        let f = self.fam_fnt(2 + size);
        #[cfg(feature = "opentype")]
        if n >= 8
            && let Some(c) = self.math_constants(f)
        {
            // Packages may also fill classic TFM slots in this font.
            // Native math uses the values in the MATH table itself.
            return match n {
                8 => c.fraction_numerator_display_style_shift_up,
                9 => c.fraction_numerator_shift_up,
                10 => c.stack_top_shift_up,
                11 => c.fraction_denominator_display_style_shift_down,
                12 => c.fraction_denominator_shift_down,
                13 | 14 => c.superscript_shift_up,
                15 => c.superscript_shift_up_cramped,
                16 | 17 => c.subscript_shift_down,
                18 => c.superscript_baseline_drop_max,
                19 => c.subscript_baseline_drop_min,
                20 | 21 => c.delimited_sub_formula_min_height,
                22 => c.axis_height,
                _ => self.font_param(n, f),
            };
        }
        self.font_param(n, f)
    }

    pub(crate) fn math_x_height(&self, size: i32) -> Scaled {
        self.mathsy(5, size)
    }

    pub(crate) fn math_quad(&self, size: i32) -> Scaled {
        self.mathsy(6, size)
    }

    pub(crate) fn num1(&self, size: i32) -> Scaled {
        self.mathsy(8, size)
    }

    pub(crate) fn num2(&self, size: i32) -> Scaled {
        self.mathsy(9, size)
    }

    pub(crate) fn num3(&self, size: i32) -> Scaled {
        self.mathsy(10, size)
    }

    pub(crate) fn denom1(&self, size: i32) -> Scaled {
        self.mathsy(11, size)
    }

    pub(crate) fn denom2(&self, size: i32) -> Scaled {
        self.mathsy(12, size)
    }

    pub(crate) fn sup1(&self, size: i32) -> Scaled {
        self.mathsy(13, size)
    }

    pub(crate) fn sup2(&self, size: i32) -> Scaled {
        self.mathsy(14, size)
    }

    pub(crate) fn sup3(&self, size: i32) -> Scaled {
        self.mathsy(15, size)
    }

    pub(crate) fn sub1(&self, size: i32) -> Scaled {
        self.mathsy(16, size)
    }

    pub(crate) fn sub2(&self, size: i32) -> Scaled {
        self.mathsy(17, size)
    }

    pub(crate) fn sup_drop(&self, size: i32) -> Scaled {
        self.mathsy(18, size)
    }

    pub(crate) fn sub_drop(&self, size: i32) -> Scaled {
        self.mathsy(19, size)
    }

    pub(crate) fn delim1(&self, size: i32) -> Scaled {
        self.mathsy(20, size)
    }

    pub(crate) fn delim2(&self, size: i32) -> Scaled {
        self.mathsy(21, size)
    }

    pub(crate) fn axis_height(&self, size: i32) -> Scaled {
        self.mathsy(22, size)
    }

    // 701
    /// Parameter `n` of the extension font (family 3) of the current size.
    fn mathex(&self, n: i32) -> Scaled {
        let f = self.fam_fnt(3 + self.cur_size);
        #[cfg(feature = "opentype")]
        if let Some(c) = self.math_constants(f) {
            return match n {
                8 => c.fraction_rule_thickness,
                9 => c.upper_limit_gap_min,
                10 => c.lower_limit_gap_min,
                11 => c.upper_limit_baseline_rise_min,
                12 => c.lower_limit_baseline_drop_min,
                13 => c.math_leading,
                _ => self.font_param(n, f),
            };
        }
        self.font_param(n, f)
    }

    pub(crate) fn default_rule_thickness(&self) -> Scaled {
        self.mathex(8)
    }

    pub(crate) fn big_op_spacing1(&self) -> Scaled {
        self.mathex(9)
    }

    pub(crate) fn big_op_spacing2(&self) -> Scaled {
        self.mathex(10)
    }

    pub(crate) fn big_op_spacing3(&self) -> Scaled {
        self.mathex(11)
    }

    pub(crate) fn big_op_spacing4(&self) -> Scaled {
        self.mathex(12)
    }

    pub(crate) fn big_op_spacing5(&self) -> Scaled {
        self.mathex(13)
    }

    // 704
    pub fn fraction_rule(&mut self, t: Scaled) -> Ptr {
        let p = self.new_rule();
        self.set_height(p, t);
        self.set_depth(p, 0);
        p
    }

    // 705
    pub fn overbar(&mut self, b: Ptr, k: Scaled, t: Scaled) -> R<Ptr> {
        let mut p = self.new_kern(k);
        self.set_link(p, b);
        let q = self.fraction_rule(t);
        self.set_link(q, p);
        p = self.new_kern(t);
        self.set_link(p, q);
        self.vpack(p, 0, ADDITIONAL)
    }

    // 709
    pub fn char_box(&mut self, f: i32, c: i32) -> Ptr {
        let q = self.char_info(f, c);
        let hd = self.height_depth(q);
        let b = self.new_null_box();
        self.set_width(b, self.char_width(f, q) + self.char_italic(f, q));
        self.set_height(b, self.char_height(f, hd));
        self.set_depth(b, self.char_depth(f, hd));
        let p = self.get_avail();
        self.set_character(p, c);
        self.set_font(p, f);
        self.set_list_ptr(b, p);
        b
    }

    // 711
    pub fn stack_into_box(&mut self, b: Ptr, f: i32, c: i32) {
        let p = self.char_box(f, c);
        self.set_link(p, self.list_ptr(b));
        self.set_list_ptr(b, p);
        self.set_height(b, self.height(p));
    }

    // 712
    pub fn height_plus_depth(&mut self, f: i32, c: i32) -> Scaled {
        let q = self.char_info(f, c);
        let hd = self.height_depth(q);
        self.char_height(f, hd) + self.char_depth(f, hd)
    }

    // 706
    pub fn var_delimiter(&mut self, d: Ptr, s: i32, v: Scaled) -> Ptr {
        #[cfg(feature = "opentype")]
        if let Some(b) = self.native_delimiter(d, s, v) {
            return b;
        }
        let mut f = NULL_FONT;
        let mut c = MIN_QUARTERWORD;
        let mut w = 0;
        let mut q = Word::ZERO;
        let mut large_attempt = false;
        let mut z = self.small_fam(d);
        let mut x = self.small_char(d);
        'found: loop {
            // 707
            // A supplementary character cannot index a TFM. Try successively
            // larger styles without changing the family number.
            if z < 256 && (z != 0 || x != MIN_QUARTERWORD) {
                let mut size = s;
                loop {
                    let g = self.family_font(z, size);
                    if g != NULL_FONT {
                        // 708
                        let mut y = x;
                        if y >= self.fnt(g).bc && y <= self.fnt(g).ec {
                            loop {
                                q = self.char_info(g, y);
                                if !self.char_exists(q) {
                                    break;
                                }
                                if self.char_tag(q) == EXT_TAG {
                                    f = g;
                                    c = y;
                                    break 'found;
                                }
                                let hd = self.height_depth(q);
                                let u = self.char_height(g, hd) + self.char_depth(g, hd);
                                if u > w {
                                    f = g;
                                    c = y;
                                    w = u;
                                    if u >= v {
                                        break 'found;
                                    }
                                }
                                if self.char_tag(q) != LIST_TAG {
                                    break;
                                }
                                y = q.b3();
                            }
                        }
                    }
                    if size == TEXT_SIZE {
                        break;
                    }
                    size -= SCRIPT_SIZE;
                }
            }
            if large_attempt {
                break 'found;
            }
            large_attempt = true;
            z = self.large_fam(d);
            x = self.large_char(d);
        }
        let b;
        if f != NULL_FONT {
            // 710
            b = if self.char_tag(q) == EXT_TAG {
                self.extensible_box(f, q, v)
            } else {
                self.char_box(f, c)
            };
            self.set_delimiter_origin(b, self.origin(d));
        } else {
            b = self.new_null_box();
            self.set_width(b, self.null_delimiter_space());
        }
        let centered = self.half(self.height(b) - self.depth(b)) - self.axis_height(s);
        self.set_shift_amount(b, centered);
        b
    }

    // 713
    /// Builds the extensible character `q` of font `f` with height plus depth `v`
    /// or more.
    fn extensible_box(&mut self, f: i32, q: Word, v: Scaled) -> Ptr {
        let b = self.new_null_box();
        self.set_type(b, VLIST_NODE);
        let r = self.font_info.get(self.fnt(f).exten_base + q.b3());
        let (top, mid, bot, rep) = (r.b0(), r.b1(), r.b2(), r.b3());
        // 714
        let u = self.height_plus_depth(f, rep);
        let mut w: Scaled = 0;
        let q = self.char_info(f, rep);
        self.set_width(b, self.char_width(f, q) + self.char_italic(f, q));
        if bot != MIN_QUARTERWORD {
            w += self.height_plus_depth(f, bot);
        }
        if mid != MIN_QUARTERWORD {
            w += self.height_plus_depth(f, mid);
        }
        if top != MIN_QUARTERWORD {
            w += self.height_plus_depth(f, top);
        }
        let mut n = 0;
        if u > 0 {
            // `saturating_add` ends the loop when `v` is near the largest integer.
            while w < v {
                w = w.saturating_add(u);
                n += 1;
                if mid != MIN_QUARTERWORD {
                    w = w.saturating_add(u);
                }
            }
        }
        if bot != MIN_QUARTERWORD {
            self.stack_into_box(b, f, bot);
        }
        for _ in 1..=n {
            self.stack_into_box(b, f, rep);
        }
        if mid != MIN_QUARTERWORD {
            self.stack_into_box(b, f, mid);
            for _ in 1..=n {
                self.stack_into_box(b, f, rep);
            }
        }
        if top != MIN_QUARTERWORD {
            self.stack_into_box(b, f, top);
        }
        self.set_depth(b, w - self.height(b));
        b
    }

    /// Gives the characters of a delimiter box the source position of the
    /// delimiter.
    fn set_delimiter_origin(&mut self, b: Ptr, origin: u32) {
        if origin == 0 {
            return;
        }
        let mut p = self.list_ptr(b);
        while p != NULL {
            if self.is_char_node(p) {
                self.set_origin(p, origin);
            } else {
                self.set_origin(self.list_ptr(p), origin);
            }
            p = self.link(p);
        }
    }

    // 715
    pub fn rebox(&mut self, mut b: Ptr, w: Scaled) -> R<Ptr> {
        if self.width(b) != w && self.list_ptr(b) != NULL {
            if self.type_(b) == VLIST_NODE {
                b = self.hpack_natural(b)?;
            }
            let mut p = self.list_ptr(b);
            if self.is_char_node(p) && self.link(p) == NULL {
                let f = self.font(p);
                let v = self.char_width(f, self.char_info(f, self.character(p)));
                if v != self.width(b) {
                    let kern = self.new_kern(self.width(b) - v);
                    self.set_link(p, kern);
                }
            }
            self.free_node(b, BOX_NODE_SIZE);
            b = self.new_glue(SS_GLUE);
            self.set_link(b, p);
            while self.link(p) != NULL {
                p = self.link(p);
            }
            let glue = self.new_glue(SS_GLUE);
            self.set_link(p, glue);
            self.hpack(b, w, EXACTLY)
        } else {
            self.set_width(b, w);
            Ok(b)
        }
    }

    // 716
    /// Integer and fraction part of the math unit `m`.
    fn mu_parts(&mut self, m: Scaled) -> (i32, Scaled) {
        let mut n = self.x_over_n(m, 0o200000);
        let mut f = self.remainder;
        if f < 0 {
            n -= 1;
            f += 0o200000;
        }
        (n, f)
    }

    /// `mu_mult(x)` for the math unit `(n, f)`.
    fn mu_mult(&mut self, x: Scaled, (n, f): (i32, Scaled)) -> Scaled {
        let y = self.xn_over_d(x, f, 0o200000);
        self.mult_and_add(n, x, y, MAX_DIMEN)
    }

    pub fn math_glue(&mut self, g: Ptr, m: Scaled) -> Ptr {
        let mu = self.mu_parts(m);
        let p = self.get_node(GLUE_SPEC_SIZE);
        let width = self.mu_mult(self.width(g), mu);
        self.set_width(p, width);
        self.set_stretch_order(p, self.stretch_order(g));
        let mut stretch = self.stretch(g);
        if self.stretch_order(p) == NORMAL {
            stretch = self.mu_mult(stretch, mu);
        }
        self.set_stretch(p, stretch);
        self.set_shrink_order(p, self.shrink_order(g));
        let mut shrink = self.shrink(g);
        if self.shrink_order(p) == NORMAL {
            shrink = self.mu_mult(shrink, mu);
        }
        self.set_shrink(p, shrink);
        p
    }

    // 717
    pub fn math_kern(&mut self, p: Ptr, m: Scaled) {
        if self.subtype(p) == MU_GLUE {
            let mu = self.mu_parts(m);
            let width = self.mu_mult(self.width(p), mu);
            self.set_width(p, width);
            self.set_subtype(p, EXPLICIT);
        }
    }

    // 718
    pub fn flush_math(&mut self) -> R {
        self.flush_node_list(self.link(self.cur_list.head));
        self.flush_node_list(self.cur_list.incompleat_noad);
        self.set_link(self.cur_list.head, NULL);
        self.cur_list.tail = self.cur_list.head;
        self.cur_list.incompleat_noad = NULL;
        Ok(())
    }
}
