//! Conversion of math lists to horizontal lists (`mlist_to_hlist`) and the
//! construction of fractions, radicals, operators, accents and scripts.

use crate::constants::*;
use crate::extcodes::*;
use crate::state::*;

// 702
fn cramped_style(style: i32) -> i32 {
    2 * (style / 2) + CRAMPED
}

fn sub_style(style: i32) -> i32 {
    2 * (style / 4) + SCRIPT_STYLE + CRAMPED
}

fn sup_style(style: i32) -> i32 {
    2 * (style / 4) + SCRIPT_STYLE + style % 2
}

fn num_style(style: i32) -> i32 {
    style + 2 - 2 * (style / 6)
}

fn denom_style(style: i32) -> i32 {
    2 * (style / 2) + CRAMPED + 2 - 2 * (style / 6)
}

fn size_of_style(style: i32) -> i32 {
    if style < SCRIPT_STYLE {
        TEXT_SIZE
    } else {
        16 * ((style - TEXT_STYLE) / 2)
    }
}

// 764
/// Spacing between neighbouring noads: row = type of the left one, column = type
/// of the right one, both counted from `ORD_NOAD`.
const MATH_SPACING: &[u8; 64] = b"0234000122*4000133**3**344*0400400*000000234000111*1111112341011";

/// `null_character` (556)
const NULL_CHARACTER: Word = Word::ZERO;

impl Engine {
    // 703
    fn set_size_and_mu(&mut self) {
        self.cur_size = size_of_style(self.cur_style);
        self.cur_mu = self.x_over_n(self.math_quad(self.cur_size), 18);
    }

    // 720
    pub fn clean_box(&mut self, p: Ptr, s: i32) -> R<Ptr> {
        let mut q;
        'found: {
            match self.math_type(p) {
                MATH_CHAR => {
                    self.cur_mlist = self.new_noad();
                    self.copy_word(self.nucleus(self.cur_mlist), p);
                }
                SUB_BOX => {
                    q = self.info(p);
                    break 'found;
                }
                SUB_MLIST => self.cur_mlist = self.info(p),
                _ => {
                    q = self.new_null_box();
                    break 'found;
                }
            }
            let save_style = self.cur_style;
            self.cur_style = s;
            self.mlist_penalties = false;
            self.mlist_to_hlist()?;
            q = self.link(TEMP_HEAD);
            self.cur_style = save_style;
            self.set_size_and_mu();
        }
        let x = if !self.is_char_node(q)
            && q != NULL
            && self.link(q) == NULL
            && self.type_(q) <= VLIST_NODE
            && self.shift_amount(q) == 0
        {
            q
        } else {
            self.hpack_natural(q)?
        };
        // 721
        q = self.list_ptr(x);
        let character = self.is_char_node(q);
        #[cfg(feature = "opentype")]
        let character = character || (q != NULL && self.native_word(q).is_some_and(|w| w.is_math));
        if character {
            let r = self.link(q);
            if r != NULL
                && self.link(r) == NULL
                && !self.is_char_node(r)
                && self.type_(r) == KERN_NODE
            {
                self.free_node(r, SMALL_NODE_SIZE);
                self.set_link(q, NULL);
            }
        }
        Ok(x)
    }

    fn math_italic(&self) -> i32 {
        #[cfg(feature = "opentype")]
        if let Some(font) = &self.fnt(self.cur_f).native {
            return char::from_u32(self.cur_c as u32)
                .and_then(|c| font.math()?.italic_correction(font.math_glyph_id(c)))
                .unwrap_or(0);
        }
        self.char_italic(self.cur_f, self.cur_i)
    }

    fn math_character_node(&mut self, origin: u32) -> R<Ptr> {
        #[cfg(feature = "opentype")]
        if let Some(font) = &self.fnt(self.cur_f).native {
            let Some(c) = char::from_u32(self.cur_c as u32) else {
                return self.confusion("math character");
            };
            return Ok(self.math_glyph(self.cur_f, c, font.math_glyph_id(c), origin));
        }
        let p = self.new_character(self.cur_f, self.cur_c)?;
        self.set_origin(p, origin);
        Ok(p)
    }

    // 722
    pub fn fetch(&mut self, a: Ptr) -> R {
        let family = self.fam(a) & 255;
        self.cur_c = self.character(a) | ((self.fam(a) >> 8) << 16);
        self.cur_f = self.family_font(family, self.cur_size);
        if self.cur_f == NULL_FONT {
            // 723
            self.print_err("");
            self.print_size(self.cur_size);
            self.print_char(i32::from(b' '));
            self.print_int(family);
            self.print_s(" is undefined (character ");
            self.print_character(self.cur_c);
            self.print_char(i32::from(b')'));
            self.help(&[
                "Somewhere in the math formula just ended, you used the",
                "stated character from an undefined font family. For example,",
                "plain TeX doesn't allow \\it or \\sl in subscripts. Proceed,",
                "and I'll try to forget that I needed that character.",
            ]);
            self.error()?;
            self.cur_i = NULL_CHARACTER;
            self.set_math_type(a, EMPTY);
        } else {
            let font = self.fnt(self.cur_f);
            #[cfg(feature = "opentype")]
            if let Some(native) = &font.native {
                // No ligature, kern or TFM successor program for this glyph.
                let missing =
                    char::from_u32(self.cur_c as u32).is_none_or(|c| native.glyph_of(c) == 0);
                self.cur_i = NULL_CHARACTER;
                if missing {
                    self.char_warning(self.cur_f, self.cur_c)?;
                    self.set_math_type(a, EMPTY);
                }
                return Ok(());
            }
            self.cur_i = if self.cur_c >= font.bc && self.cur_c <= font.ec {
                self.char_info(self.cur_f, self.cur_c)
            } else {
                NULL_CHARACTER
            };
            if !self.char_exists(self.cur_i) {
                self.char_warning(self.cur_f, self.cur_c)?;
                self.set_math_type(a, EMPTY);
                self.cur_i = NULL_CHARACTER;
            }
        }
        Ok(())
    }

    // 725
    fn new_hlist(&self, q: Ptr) -> Ptr {
        self.mem_sc(self.nucleus(q))
    }

    fn set_new_hlist(&mut self, q: Ptr, p: Ptr) {
        self.set_mem_sc(self.nucleus(q), p);
    }

    /// `info(nucleus(q)):=x; math_type(nucleus(q)):=sub_box`
    fn set_nucleus_box(&mut self, q: Ptr, x: Ptr) {
        self.set_info(self.nucleus(q), x);
        self.set_math_type(self.nucleus(q), SUB_BOX);
    }

    // 734
    pub fn make_over(&mut self, q: Ptr) -> R {
        let x = self.clean_box(self.nucleus(q), cramped_style(self.cur_style))?;
        let thickness = self.default_rule_thickness();
        let y = self.overbar(x, 3 * thickness, thickness)?;
        self.set_nucleus_box(q, y);
        Ok(())
    }

    // 735
    pub fn make_under(&mut self, q: Ptr) -> R {
        let x = self.clean_box(self.nucleus(q), self.cur_style)?;
        let p = self.new_kern(3 * self.default_rule_thickness());
        self.set_link(x, p);
        let rule = self.fraction_rule(self.default_rule_thickness());
        self.set_link(p, rule);
        let y = self.vpack(x, 0, ADDITIONAL)?;
        let delta = self.height(y) + self.depth(y) + self.default_rule_thickness();
        self.set_height(y, self.height(x));
        self.set_depth(y, delta - self.height(y));
        self.set_nucleus_box(q, y);
        Ok(())
    }

    // 736
    pub fn make_vcenter(&mut self, q: Ptr) -> R {
        let v = self.info(self.nucleus(q));
        if self.type_(v) != VLIST_NODE {
            return self.confusion("vcenter");
        }
        let delta = self.height(v) + self.depth(v);
        let height = self.axis_height(self.cur_size) + self.half(delta);
        self.set_height(v, height);
        self.set_depth(v, delta - height);
        Ok(())
    }

    // 737
    pub fn make_radical(&mut self, q: Ptr) -> R {
        let x = self.clean_box(self.nucleus(q), cramped_style(self.cur_style))?;
        #[cfg(feature = "opentype")]
        let native = self.native_radical(self.left_delimiter(q), self.height(x) + self.depth(x));
        #[cfg(not(feature = "opentype"))]
        let native: Option<(Ptr, Scaled, Scaled)> = None;
        let (y, mut clr, rule) = native.unwrap_or_else(|| {
            let thickness = self.default_rule_thickness();
            let clr = if self.cur_style < TEXT_STYLE {
                thickness + self.math_x_height(self.cur_size).abs() / 4
            } else {
                thickness + thickness.abs() / 4
            };
            let y = self.var_delimiter(
                self.left_delimiter(q),
                self.cur_size,
                self.height(x) + self.depth(x) + clr + thickness,
            );
            (y, clr, self.height(y))
        });
        let offset = self.height(y) - rule;
        let delta = self.depth(y) + offset - (self.height(x) + self.depth(x) + clr);
        if delta > 0 {
            clr += self.half(delta);
        }
        self.set_shift_amount(y, offset - (self.height(x) + clr));
        let bar = self.overbar(x, clr, rule)?;
        self.set_link(y, bar);
        let z = self.hpack_natural(y)?;
        self.set_nucleus_box(q, z);
        Ok(())
    }

    // 738
    pub fn make_math_accent(&mut self, q: Ptr) -> R {
        self.fetch(self.accent_chr(q))?;
        if self.math_type(self.accent_chr(q)) == EMPTY {
            return Ok(());
        }
        let mut i = self.cur_i;
        let mut c = self.cur_c;
        let f = self.cur_f;
        let s = self.accent_skew(q)?;
        let mut x = self.clean_box(self.nucleus(q), cramped_style(self.cur_style))?;
        let w = self.width(x);
        let mut h = self.height(x);
        // 740
        while self.char_tag(i) == LIST_TAG {
            let y = i.b3();
            i = self.char_info(f, y);
            if !self.char_exists(i) || self.char_width(f, i) > w {
                break;
            }
            c = y;
        }
        let limit = self.x_height(f);
        #[cfg(feature = "opentype")]
        let limit = self
            .math_constants(f)
            .map_or(limit, |c| c.accent_base_height);
        let mut delta = h.min(limit);
        // The original nucleus supplies both the accent attachment and
        // the target width. Scripts added below can change both.
        #[cfg(feature = "opentype")]
        let native = self.native_accent(q, f, c, x);
        if (self.math_type(self.supscr(q)) != EMPTY || self.math_type(self.subscr(q)) != EMPTY)
            && self.math_type(self.nucleus(q)) == MATH_CHAR
        {
            // 742
            self.flush_node_list(x);
            x = self.new_noad();
            self.copy_word(self.nucleus(x), self.nucleus(q));
            self.copy_word(self.supscr(x), self.supscr(q));
            self.copy_word(self.subscr(x), self.subscr(q));
            self.clear_field(self.supscr(q));
            self.clear_field(self.subscr(q));
            self.set_math_type(self.nucleus(q), SUB_MLIST);
            self.set_info(self.nucleus(q), x);
            x = self.clean_box(self.nucleus(q), self.cur_style)?;
            delta = delta + self.height(x) - h;
            h = self.height(x);
        }
        #[cfg(not(feature = "opentype"))]
        let native: Option<(Ptr, Scaled)> = None;
        let (mut y, shift) = native.unwrap_or_else(|| {
            let y = self.char_box(f, c);
            self.set_origin(self.list_ptr(y), self.origin(self.accent_chr(q)));
            (y, s + self.half(w - self.width(y)))
        });
        self.set_shift_amount(y, shift);
        self.set_width(y, 0);
        #[cfg(feature = "opentype")]
        if self.subtype(q) & crate::mathbuild::BOTTOM_ACCENT != 0 {
            // Keep the baseline of the nucleus and stack the mark
            // directly beneath it, without the top accent's overlap.
            self.set_link(x, y);
            let b = self.vpack(x, 0, ADDITIONAL)?;
            self.set_width(b, self.width(x));
            self.set_shift_amount(b, self.height(b) - h);
            self.set_nucleus_box(q, b);
            return Ok(());
        }
        let p = self.new_kern(-delta);
        self.set_link(p, x);
        self.set_link(y, p);
        y = self.vpack(y, 0, ADDITIONAL)?;
        self.set_width(y, self.width(x));
        if self.height(y) < h {
            // 739
            let p = self.new_kern(h - self.height(y));
            self.set_link(p, self.list_ptr(y));
            self.set_list_ptr(y, p);
            self.set_height(y, h);
        }
        self.set_nucleus_box(q, y);
        Ok(())
    }

    // 741
    /// The kern between the nucleus of `q` and the skew character of its font.
    fn accent_skew(&mut self, q: Ptr) -> R<Scaled> {
        if self.math_type(self.nucleus(q)) != MATH_CHAR {
            return Ok(0);
        }
        self.fetch(self.nucleus(q))?;
        if self.char_tag(self.cur_i) != LIG_TAG {
            return Ok(0);
        }
        let mut a = self.lig_kern_start(self.cur_f, self.cur_i);
        self.cur_i = self.font_info.get(a);
        if self.cur_i.b0() > STOP_FLAG {
            a = self.lig_kern_restart(self.cur_f, self.cur_i);
            self.cur_i = self.font_info.get(a);
        }
        loop {
            if self.cur_i.b1() == self.fnt(self.cur_f).skew_char {
                if self.cur_i.b2() >= KERN_FLAG && self.cur_i.b0() <= STOP_FLAG {
                    return Ok(self.char_kern(self.cur_f, self.cur_i));
                }
                return Ok(0);
            }
            if self.cur_i.b0() >= STOP_FLAG {
                return Ok(0);
            }
            a = a + self.cur_i.b0() + 1;
            self.cur_i = self.font_info.get(a);
        }
    }

    // 743
    pub fn make_fraction(&mut self, q: Ptr) -> R {
        if self.thickness(q) == DEFAULT_CODE {
            self.set_thickness(q, self.default_rule_thickness());
        }
        let thickness = self.thickness(q);
        // 744
        let mut x = self.clean_box(self.numerator(q), num_style(self.cur_style))?;
        let mut z = self.clean_box(self.denominator(q), denom_style(self.cur_style))?;
        if self.width(x) < self.width(z) {
            x = self.rebox(x, self.width(z))?;
        } else {
            z = self.rebox(z, self.width(x))?;
        }
        let (mut shift_up, mut shift_down);
        if self.cur_style < TEXT_STYLE {
            shift_up = self.num1(self.cur_size);
            shift_down = self.denom1(self.cur_size);
        } else {
            shift_down = self.denom2(self.cur_size);
            shift_up = if thickness != 0 {
                self.num2(self.cur_size)
            } else {
                self.num3(self.cur_size)
            };
        }
        let axis = self.axis_height(self.cur_size);
        // Half of the rule thickness; not used without a fraction line.
        let mut half_rule = 0;
        if thickness == 0 {
            // 745
            let clr = if self.cur_style < TEXT_STYLE {
                7 * self.default_rule_thickness()
            } else {
                3 * self.default_rule_thickness()
            };
            let delta =
                self.half(clr - ((shift_up - self.depth(x)) - (self.height(z) - shift_down)));
            if delta > 0 {
                shift_up += delta;
                shift_down += delta;
            }
        } else {
            // 746
            let clr = if self.cur_style < TEXT_STYLE {
                3 * thickness
            } else {
                thickness
            };
            half_rule = self.half(thickness);
            let delta1 = clr - ((shift_up - self.depth(x)) - (axis + half_rule));
            let delta2 = clr - ((axis - half_rule) - (self.height(z) - shift_down));
            if delta1 > 0 {
                shift_up += delta1;
            }
            if delta2 > 0 {
                shift_down += delta2;
            }
        }
        // 747
        let v = self.new_null_box();
        self.set_type(v, VLIST_NODE);
        self.set_height(v, shift_up + self.height(x));
        self.set_depth(v, self.depth(z) + shift_down);
        self.set_width(v, self.width(x));
        let mut p;
        if thickness == 0 {
            p = self.new_kern((shift_up - self.depth(x)) - (self.height(z) - shift_down));
            self.set_link(p, z);
        } else {
            let y = self.fraction_rule(thickness);
            p = self.new_kern((axis - half_rule) - (self.height(z) - shift_down));
            self.set_link(y, p);
            self.set_link(p, z);
            p = self.new_kern((shift_up - self.depth(x)) - (axis + half_rule));
            self.set_link(p, y);
        }
        self.set_link(x, p);
        self.set_list_ptr(v, x);
        // 748
        let delta = if self.cur_style < TEXT_STYLE {
            self.delim1(self.cur_size)
        } else {
            self.delim2(self.cur_size)
        };
        x = self.var_delimiter(self.left_delimiter(q), self.cur_size, delta);
        self.set_link(x, v);
        z = self.var_delimiter(self.right_delimiter(q), self.cur_size, delta);
        self.set_link(v, z);
        let hlist = self.hpack_natural(x)?;
        self.set_new_hlist(q, hlist);
        Ok(())
    }

    // 749
    pub fn make_op(&mut self, q: Ptr) -> R<Scaled> {
        if self.subtype(q) == NORMAL && self.cur_style < TEXT_STYLE {
            self.set_subtype(q, LIMITS);
        }
        let mut delta = 0;
        if self.math_type(self.nucleus(q)) == MATH_CHAR {
            self.fetch(self.nucleus(q))?;
            if self.cur_style < TEXT_STYLE && self.char_tag(self.cur_i) == LIST_TAG {
                let c = self.cur_i.b3();
                let i = self.char_info(self.cur_f, c);
                if self.char_exists(i) {
                    self.cur_c = c;
                    self.cur_i = i;
                    self.set_character(self.nucleus(q), c);
                }
            }
            delta = self.math_italic();
            let x = self.clean_box(self.nucleus(q), self.cur_style)?;
            if self.math_type(self.subscr(q)) != EMPTY && self.subtype(q) != LIMITS {
                self.set_width(x, self.width(x) - delta);
            }
            let centered =
                self.half(self.height(x) - self.depth(x)) - self.axis_height(self.cur_size);
            self.set_shift_amount(x, centered);
            self.set_nucleus_box(q, x);
        }
        if self.subtype(q) == LIMITS {
            self.attach_limits(q, delta)?;
        }
        Ok(delta)
    }

    // 750
    /// Puts the scripts of the operator `q` above and below it.
    fn attach_limits(&mut self, q: Ptr, delta: Scaled) -> R {
        let mut x = self.clean_box(self.supscr(q), sup_style(self.cur_style))?;
        let mut y = self.clean_box(self.nucleus(q), self.cur_style)?;
        let mut z = self.clean_box(self.subscr(q), sub_style(self.cur_style))?;
        let v = self.new_null_box();
        self.set_type(v, VLIST_NODE);
        self.set_width(v, self.width(y));
        if self.width(x) > self.width(v) {
            self.set_width(v, self.width(x));
        }
        if self.width(z) > self.width(v) {
            self.set_width(v, self.width(z));
        }
        x = self.rebox(x, self.width(v))?;
        y = self.rebox(y, self.width(v))?;
        z = self.rebox(z, self.width(v))?;
        let skew = self.half(delta);
        self.set_shift_amount(x, skew);
        self.set_shift_amount(z, -skew);
        self.set_height(v, self.height(y));
        self.set_depth(v, self.depth(y));
        // 751
        let padding = self.big_op_spacing5();
        if self.math_type(self.supscr(q)) == EMPTY {
            self.free_node(x, BOX_NODE_SIZE);
            self.set_list_ptr(v, y);
        } else {
            let mut shift_up = self.big_op_spacing3() - self.depth(x);
            if shift_up < self.big_op_spacing1() {
                shift_up = self.big_op_spacing1();
            }
            let mut p = self.new_kern(shift_up);
            self.set_link(p, y);
            self.set_link(x, p);
            p = self.new_kern(padding);
            self.set_link(p, x);
            self.set_list_ptr(v, p);
            self.set_height(
                v,
                self.height(v) + padding + self.height(x) + self.depth(x) + shift_up,
            );
        }
        if self.math_type(self.subscr(q)) == EMPTY {
            self.free_node(z, BOX_NODE_SIZE);
        } else {
            let mut shift_down = self.big_op_spacing4() - self.height(z);
            if shift_down < self.big_op_spacing2() {
                shift_down = self.big_op_spacing2();
            }
            let mut p = self.new_kern(shift_down);
            self.set_link(y, p);
            self.set_link(p, z);
            p = self.new_kern(padding);
            self.set_link(z, p);
            self.set_depth(
                v,
                self.depth(v) + padding + self.height(z) + self.depth(z) + shift_down,
            );
        }
        self.set_new_hlist(q, v);
        Ok(())
    }

    // 752
    pub fn make_ord(&mut self, q: Ptr) -> R {
        'restart: loop {
            if self.math_type(self.subscr(q)) != EMPTY
                || self.math_type(self.supscr(q)) != EMPTY
                || self.math_type(self.nucleus(q)) != MATH_CHAR
            {
                return Ok(());
            }
            let p = self.link(q);
            if p == NULL
                || self.type_(p) < ORD_NOAD
                || self.type_(p) > PUNCT_NOAD
                || self.math_type(self.nucleus(p)) != MATH_CHAR
                || self.fam(self.nucleus(p)) != self.fam(self.nucleus(q))
            {
                return Ok(());
            }
            self.set_math_type(self.nucleus(q), MATH_TEXT_CHAR);
            self.fetch(self.nucleus(q))?;
            if self.char_tag(self.cur_i) != LIG_TAG {
                return Ok(());
            }
            let mut a = self.lig_kern_start(self.cur_f, self.cur_i);
            self.cur_c = self.character(self.nucleus(p));
            self.cur_i = self.font_info.get(a);
            if self.cur_i.b0() > STOP_FLAG {
                a = self.lig_kern_restart(self.cur_f, self.cur_i);
                self.cur_i = self.font_info.get(a);
            }
            loop {
                // 753
                let i = self.cur_i;
                if i.b1() == self.cur_c && i.b0() <= STOP_FLAG {
                    if i.b2() >= KERN_FLAG {
                        let kern = self.new_kern(self.char_kern(self.cur_f, i));
                        self.set_link(kern, self.link(q));
                        self.set_link(q, kern);
                        return Ok(());
                    }
                    self.check_math_interrupt()?;
                    match i.b2() {
                        1 | 5 => self.set_character(self.nucleus(q), i.b3()),
                        2 | 6 => self.set_character(self.nucleus(p), i.b3()),
                        3 | 7 | 11 => {
                            let r = self.new_noad();
                            self.set_character(self.nucleus(r), i.b3());
                            self.set_fam(self.nucleus(r), self.fam(self.nucleus(q)));
                            self.set_origin(self.nucleus(r), self.origin(self.nucleus(q)));
                            self.set_link(q, r);
                            self.set_link(r, p);
                            let kind = if i.b2() < 11 {
                                MATH_CHAR
                            } else {
                                MATH_TEXT_CHAR
                            };
                            self.set_math_type(self.nucleus(r), kind);
                        }
                        _ => {
                            self.set_link(q, self.link(p));
                            self.set_character(self.nucleus(q), i.b3());
                            self.copy_word(self.subscr(q), self.subscr(p));
                            self.copy_word(self.supscr(q), self.supscr(p));
                            self.free_node(p, NOAD_SIZE);
                        }
                    }
                    if i.b2() > 3 {
                        return Ok(());
                    }
                    self.set_math_type(self.nucleus(q), MATH_CHAR);
                    continue 'restart;
                }
                if i.b0() >= STOP_FLAG {
                    return Ok(());
                }
                a = a + i.b0() + 1;
                self.cur_i = self.font_info.get(a);
            }
        }
    }

    /// `check_interrupt` (96): the host can stop an endless ligature loop.
    fn check_math_interrupt(&mut self) -> R {
        let cancelled = self.host.0.as_mut().is_some_and(|host| host.cancelled());
        if cancelled {
            Err(Halt::Cancelled)
        } else {
            Ok(())
        }
    }

    // 756
    pub fn make_scripts(&mut self, q: Ptr, delta: Scaled) -> R {
        let (mut shift_up, mut shift_down) = (0, 0);
        // For a MATH font each script clearance is specified separately.
        #[cfg(feature = "opentype")]
        let constants = self.math_constants(self.fam_fnt(2 + self.cur_size));
        let p = self.new_hlist(q);
        let character = self.is_char_node(p);
        #[cfg(feature = "opentype")]
        let character = character || (p != NULL && self.native_word(p).is_some_and(|w| w.is_math));
        if !character {
            let z = self.hpack_natural(p)?;
            let t = if self.cur_style < SCRIPT_STYLE {
                SCRIPT_SIZE
            } else {
                SCRIPT_SCRIPT_SIZE
            };
            shift_up = self.height(z) - self.sup_drop(t);
            shift_down = self.depth(z) + self.sub_drop(t);
            self.free_node(z, BOX_NODE_SIZE);
        }
        let mut x;
        #[cfg(feature = "opentype")]
        let kern;
        if self.math_type(self.supscr(q)) == EMPTY {
            // 757
            x = self.clean_box(self.subscr(q), sub_style(self.cur_style))?;
            self.set_width(x, self.width(x) + self.script_space());
            if shift_down < self.sub1(self.cur_size) {
                shift_down = self.sub1(self.cur_size);
            }
            let top = (self.math_x_height(self.cur_size) * 4).abs() / 5;
            #[cfg(feature = "opentype")]
            let top = constants.map_or(top, |c| c.subscript_top_max);
            let clr = self.height(x) - top;
            if shift_down < clr {
                shift_down = clr;
            }
            self.set_shift_amount(x, shift_down);
            #[cfg(feature = "opentype")]
            {
                kern = self.native_script_kern(p, x, false, shift_down);
            }
        } else {
            // 758
            x = self.clean_box(self.supscr(q), sup_style(self.cur_style))?;
            self.set_width(x, self.width(x) + self.script_space());
            let mut clr = if self.cur_style % 2 != 0 {
                self.sup3(self.cur_size)
            } else if self.cur_style < TEXT_STYLE {
                self.sup1(self.cur_size)
            } else {
                self.sup2(self.cur_size)
            };
            if shift_up < clr {
                shift_up = clr;
            }
            let bottom = self.math_x_height(self.cur_size).abs() / 4;
            #[cfg(feature = "opentype")]
            let bottom = constants.map_or(bottom, |c| c.superscript_bottom_min);
            clr = self.depth(x) + bottom;
            if shift_up < clr {
                shift_up = clr;
            }
            if self.math_type(self.subscr(q)) == EMPTY {
                self.set_shift_amount(x, -shift_up);
                #[cfg(feature = "opentype")]
                {
                    kern = self.native_script_kern(p, x, true, shift_up);
                }
            } else {
                // 759
                let y = self.clean_box(self.subscr(q), sub_style(self.cur_style))?;
                self.set_width(y, self.width(y) + self.script_space());
                if shift_down < self.sub2(self.cur_size) {
                    shift_down = self.sub2(self.cur_size);
                }
                let gap = 4 * self.default_rule_thickness();
                #[cfg(feature = "opentype")]
                let gap = constants.map_or(gap, |c| c.sub_superscript_gap_min);
                clr = gap - ((shift_up - self.depth(x)) - (self.height(y) - shift_down));
                if clr > 0 {
                    shift_down += clr;
                    let bottom = (self.math_x_height(self.cur_size) * 4).abs() / 5;
                    #[cfg(feature = "opentype")]
                    let bottom =
                        constants.map_or(bottom, |c| c.superscript_bottom_max_with_subscript);
                    clr = bottom - (shift_up - self.depth(x));
                    if clr > 0 {
                        shift_up += clr;
                        shift_down -= clr;
                    }
                }
                // In a pair the subscript sets the horizontal kern.
                // Keep the superscript aligned to its italic correction.
                #[cfg(feature = "opentype")]
                let delta = {
                    kern = self.native_script_kern(p, y, false, shift_down);
                    delta.saturating_sub(kern)
                };
                self.set_shift_amount(x, delta);
                let p = self.new_kern((shift_up - self.depth(x)) - (self.height(y) - shift_down));
                self.set_link(x, p);
                self.set_link(p, y);
                x = self.vpack(x, 0, ADDITIONAL)?;
                self.set_shift_amount(x, shift_down);
            }
        }
        #[cfg(feature = "opentype")]
        if kern != 0 {
            let node = self.new_kern(kern);
            self.set_link(node, x);
            x = node;
        }
        let mut p = self.new_hlist(q);
        if p == NULL {
            self.set_new_hlist(q, x);
        } else {
            while self.link(p) != NULL {
                p = self.link(p);
            }
            self.set_link(p, x);
        }
        Ok(())
    }

    /// Whether the noad `q` is the delimiter of `\middle`.
    fn is_middle_noad(&self, q: Ptr) -> bool {
        self.type_(q) == RIGHT_NOAD && self.subtype(q) == MIDDLE_NOAD
    }

    // 762
    pub fn make_left_right(&mut self, q: Ptr, style: i32, max_d: Scaled, max_h: Scaled) -> i32 {
        self.cur_size = size_of_style(style);
        let mut delta2 = max_d + self.axis_height(self.cur_size);
        let mut delta1 = max_h + max_d - delta2;
        if delta2 > delta1 {
            delta1 = delta2;
        }
        // `\delimiterfactor` is any integer, so the product may overflow.
        let mut delta = (delta1 / 500).wrapping_mul(self.delimiter_factor());
        delta2 = delta1
            .wrapping_add(delta1)
            .wrapping_sub(self.delimiter_shortfall());
        if delta < delta2 {
            delta = delta2;
        }
        // `delimiter(q)` is the same word as `nucleus(q)`.
        let b = self.var_delimiter(self.nucleus(q), self.cur_size, delta);
        self.set_new_hlist(q, b);
        self.type_(q) - (LEFT_NOAD - OPEN_NOAD)
    }

    // 726
    pub fn mlist_to_hlist(&mut self) -> R {
        let mlist = self.cur_mlist;
        let penalties = self.mlist_penalties;
        let style = self.cur_style;
        let mut q = mlist;
        let mut r = NULL;
        let mut r_type = OP_NOAD;
        let (mut max_h, mut max_d) = (0, 0);
        self.set_size_and_mu();
        while q != NULL {
            // 727
            match self.first_pass(q, r, r_type)? {
                Done::CheckDimensions => {
                    let z = self.hpack_natural(self.new_hlist(q))?;
                    max_h = max_h.max(self.height(z));
                    max_d = max_d.max(self.depth(z));
                    self.free_node(z, BOX_NODE_SIZE);
                    r = q;
                    r_type = self.type_(r);
                }
                Done::WithNoad => {
                    r = q;
                    r_type = self.type_(r);
                    if self.is_middle_noad(q) {
                        r_type = LEFT_NOAD; // what follows is at the left of a segment
                        self.cur_style = style;
                        self.set_size_and_mu();
                    }
                }
                Done::WithNode => {}
                Done::WithRule => {
                    max_h = max_h.max(self.height(q));
                    max_d = max_d.max(self.depth(q));
                }
            }
            q = self.link(q);
        }
        // 729
        if r_type == BIN_NOAD {
            self.set_type(r, ORD_NOAD);
        }
        // 760
        let mut p = TEMP_HEAD;
        self.set_link(p, NULL);
        q = mlist;
        r_type = 0;
        self.cur_style = style;
        self.set_size_and_mu();
        'done: while q != NULL {
            // 761
            let mut t = ORD_NOAD;
            let mut s = NOAD_SIZE;
            let mut pen = INF_PENALTY;
            'delete_q: {
                match self.type_(q) {
                    OP_NOAD | OPEN_NOAD | CLOSE_NOAD | PUNCT_NOAD | INNER_NOAD => {
                        t = self.type_(q);
                    }
                    BIN_NOAD => {
                        t = BIN_NOAD;
                        pen = self.bin_op_penalty();
                    }
                    REL_NOAD => {
                        t = REL_NOAD;
                        pen = self.rel_penalty();
                    }
                    ORD_NOAD | VCENTER_NOAD | OVER_NOAD | UNDER_NOAD => {}
                    RADICAL_NOAD => s = RADICAL_NOAD_SIZE,
                    ACCENT_NOAD => s = ACCENT_NOAD_SIZE,
                    FRACTION_NOAD => s = FRACTION_NOAD_SIZE,
                    LEFT_NOAD | RIGHT_NOAD => {
                        t = self.make_left_right(q, style, max_d, max_h);
                        if self.config.extended {
                            // Every segment starts and ends in the initial style.
                            self.cur_style = style;
                            self.set_size_and_mu();
                        }
                    }
                    STYLE_NODE => {
                        // 763
                        self.cur_style = self.subtype(q);
                        s = STYLE_NODE_SIZE;
                        self.set_size_and_mu();
                        break 'delete_q;
                    }
                    WHATSIT_NODE | PENALTY_NODE | RULE_NODE | DISC_NODE | ADJUST_NODE
                    | INS_NODE | MARK_NODE | GLUE_NODE | KERN_NODE => {
                        self.set_link(p, q);
                        p = q;
                        q = self.link(q);
                        self.set_link(p, NULL);
                        continue 'done;
                    }
                    _ => return self.confusion("mlist3"),
                }
                // 766
                if r_type > 0 {
                    let x = match MATH_SPACING[((r_type - ORD_NOAD) * 8 + t - ORD_NOAD) as usize] {
                        b'0' => 0,
                        b'1' if self.cur_style < SCRIPT_STYLE => THIN_MU_SKIP_CODE,
                        b'2' => THIN_MU_SKIP_CODE,
                        b'3' if self.cur_style < SCRIPT_STYLE => MED_MU_SKIP_CODE,
                        b'4' if self.cur_style < SCRIPT_STYLE => THICK_MU_SKIP_CODE,
                        b'1' | b'3' | b'4' => 0,
                        _ => return self.confusion("mlist4"),
                    };
                    if x != 0 {
                        let y = self.math_glue(self.glue_par(x), self.cur_mu);
                        let z = self.new_glue(y);
                        self.set_glue_ref_count(y, NULL);
                        self.set_link(p, z);
                        p = z;
                        self.set_subtype(z, x + 1);
                    }
                }
                // 767
                let hlist = self.new_hlist(q);
                if hlist != NULL {
                    self.set_link(p, hlist);
                    while self.link(p) != NULL {
                        p = self.link(p);
                    }
                }
                if penalties && self.link(q) != NULL && pen < INF_PENALTY {
                    let next_type = self.type_(self.link(q));
                    if next_type != PENALTY_NODE && next_type != REL_NOAD {
                        let z = self.new_penalty(pen);
                        self.set_link(p, z);
                        p = z;
                    }
                }
                r_type = if self.is_middle_noad(q) { OPEN_NOAD } else { t };
            }
            r = q;
            q = self.link(q);
            self.free_node(r, s);
        }
        Ok(())
    }

    // 728
    /// Processes one item in the first pass; `r` is the noad before it (or null).
    fn first_pass(&mut self, q: Ptr, r: Ptr, r_type: i32) -> R<Done> {
        let mut delta = 0;
        if self.type_(q) == BIN_NOAD
            && matches!(
                r_type,
                BIN_NOAD | OP_NOAD | REL_NOAD | OPEN_NOAD | PUNCT_NOAD | LEFT_NOAD
            )
        {
            self.set_type(q, ORD_NOAD);
        }
        match self.type_(q) {
            BIN_NOAD => {}
            REL_NOAD | CLOSE_NOAD | PUNCT_NOAD | RIGHT_NOAD => {
                // 729
                if r_type == BIN_NOAD {
                    self.set_type(r, ORD_NOAD);
                }
                if self.type_(q) == RIGHT_NOAD {
                    return Ok(Done::WithNoad);
                }
            }
            // 733
            LEFT_NOAD => return Ok(Done::WithNoad),
            FRACTION_NOAD => {
                self.make_fraction(q)?;
                return Ok(Done::CheckDimensions);
            }
            OP_NOAD => {
                delta = self.make_op(q)?;
                if self.subtype(q) == LIMITS {
                    return Ok(Done::CheckDimensions);
                }
            }
            ORD_NOAD => self.make_ord(q)?,
            OPEN_NOAD | INNER_NOAD => {}
            RADICAL_NOAD => self.make_radical(q)?,
            OVER_NOAD => self.make_over(q)?,
            UNDER_NOAD => self.make_under(q)?,
            ACCENT_NOAD => self.make_math_accent(q)?,
            VCENTER_NOAD => self.make_vcenter(q)?,
            // 730
            STYLE_NODE => {
                self.cur_style = self.subtype(q);
                self.set_size_and_mu();
                return Ok(Done::WithNode);
            }
            CHOICE_NODE => {
                self.choose_mlist(q);
                return Ok(Done::WithNode);
            }
            INS_NODE | MARK_NODE | ADJUST_NODE | WHATSIT_NODE | PENALTY_NODE | DISC_NODE => {
                return Ok(Done::WithNode);
            }
            RULE_NODE => return Ok(Done::WithRule),
            GLUE_NODE => {
                // 732
                if self.subtype(q) == MU_GLUE {
                    let x = self.glue_ptr(q);
                    let y = self.math_glue(x, self.cur_mu);
                    self.delete_glue_ref(x);
                    self.set_glue_ptr(q, y);
                    self.set_subtype(q, NORMAL);
                } else if self.cur_size != TEXT_SIZE && self.subtype(q) == COND_MATH_GLUE {
                    let p = self.link(q);
                    if p != NULL && (self.type_(p) == GLUE_NODE || self.type_(p) == KERN_NODE) {
                        self.set_link(q, self.link(p));
                        self.set_link(p, NULL);
                        self.flush_node_list(p);
                    }
                }
                return Ok(Done::WithNode);
            }
            KERN_NODE => {
                self.math_kern(q, self.cur_mu);
                return Ok(Done::WithNode);
            }
            _ => return self.confusion("mlist1"),
        }
        // 754
        let nucleus = self.nucleus(q);
        let p = match self.math_type(nucleus) {
            MATH_CHAR | MATH_TEXT_CHAR => {
                // 755
                self.fetch(nucleus)?;
                if self.math_type(nucleus) != EMPTY {
                    delta = self.math_italic();
                    let p = self.math_character_node(self.origin(nucleus))?;
                    if self.math_type(nucleus) == MATH_TEXT_CHAR && self.space(self.cur_f) != 0 {
                        delta = 0;
                    }
                    if self.math_type(self.subscr(q)) == EMPTY && delta != 0 {
                        let kern = self.new_kern(delta);
                        self.set_link(p, kern);
                        delta = 0;
                    }
                    p
                } else {
                    NULL
                }
            }
            EMPTY => NULL,
            SUB_BOX => self.info(nucleus),
            SUB_MLIST => {
                self.cur_mlist = self.info(nucleus);
                let save_style = self.cur_style;
                self.mlist_penalties = false;
                self.mlist_to_hlist()?;
                self.cur_style = save_style;
                self.set_size_and_mu();
                self.hpack_natural(self.link(TEMP_HEAD))?
            }
            _ => return self.confusion("mlist2"),
        };
        self.set_new_hlist(q, p);
        if self.math_type(self.subscr(q)) == EMPTY && self.math_type(self.supscr(q)) == EMPTY {
            return Ok(Done::CheckDimensions);
        }
        self.make_scripts(q, delta)?;
        Ok(Done::CheckDimensions)
    }

    // 731
    /// Turns the choice node `q` into a style node followed by the chosen mlist.
    fn choose_mlist(&mut self, q: Ptr) {
        let mut p;
        match self.cur_style / 2 {
            0 => {
                p = self.display_mlist(q);
                self.set_display_mlist(q, NULL);
            }
            1 => {
                p = self.text_mlist(q);
                self.set_text_mlist(q, NULL);
            }
            2 => {
                p = self.script_mlist(q);
                self.set_script_mlist(q, NULL);
            }
            _ => {
                p = self.script_script_mlist(q);
                self.set_script_script_mlist(q, NULL);
            }
        }
        self.flush_node_list(self.display_mlist(q));
        self.flush_node_list(self.text_mlist(q));
        self.flush_node_list(self.script_mlist(q));
        self.flush_node_list(self.script_script_mlist(q));
        self.set_type(q, STYLE_NODE);
        self.set_subtype(q, self.cur_style);
        self.set_width(q, 0);
        self.set_depth(q, 0);
        if p != NULL {
            let z = self.link(q);
            self.set_link(q, p);
            while self.link(p) != NULL {
                p = self.link(p);
            }
            self.set_link(p, z);
        }
    }
}

/// How the first pass left an item of the mlist (the labels of section 726).
enum Done {
    /// The noad has been translated into `new_hlist(q)`.
    CheckDimensions,
    /// A delimiter noad; its size is found in the second pass.
    WithNoad,
    WithNode,
    /// A rule counts for the height and depth of the list.
    WithRule,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_of_subformulas() {
        assert_eq!(sup_style(DISPLAY_STYLE), SCRIPT_STYLE);
        assert_eq!(sup_style(TEXT_STYLE + CRAMPED), SCRIPT_STYLE + CRAMPED);
        assert_eq!(sub_style(SCRIPT_STYLE), SCRIPT_SCRIPT_STYLE + CRAMPED);
        assert_eq!(num_style(DISPLAY_STYLE), TEXT_STYLE);
        assert_eq!(num_style(SCRIPT_SCRIPT_STYLE), SCRIPT_SCRIPT_STYLE);
        assert_eq!(denom_style(TEXT_STYLE), SCRIPT_STYLE + CRAMPED);
        assert_eq!(denom_style(7), 7);
        assert_eq!(size_of_style(TEXT_STYLE + CRAMPED), TEXT_SIZE);
        assert_eq!(size_of_style(SCRIPT_STYLE), SCRIPT_SIZE);
        assert_eq!(size_of_style(7), SCRIPT_SCRIPT_SIZE);
    }

    #[test]
    fn spacing_table() {
        let at = |a: i32, b: i32| MATH_SPACING[((a - ORD_NOAD) * 8 + b - ORD_NOAD) as usize];
        assert_eq!(at(ORD_NOAD, REL_NOAD), b'4');
        assert_eq!(at(BIN_NOAD, ORD_NOAD), b'3');
        assert_eq!(at(BIN_NOAD, BIN_NOAD), b'*');
        assert_eq!(at(OP_NOAD, OP_NOAD), b'2');
        assert_eq!(at(INNER_NOAD, INNER_NOAD), b'1');
        assert_eq!(at(PUNCT_NOAD, CLOSE_NOAD), b'1');
    }
}
