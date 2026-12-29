//! Displaying, destroying and copying node lists (parts 12 to 14, sections 690 to
//! 698, and the whatsit cases 1356 to 1358).
//!
//! Boxes can be nested deeply, so destroying and copying keep their own list of
//! sublists still to do instead of calling themselves.

use crate::constants::*;
use crate::extcodes::*;
use crate::pdfext::{PDF_NODE_SIZE, is_pdf_node};
use crate::state::*;
use crate::texxet::{BEGIN_M_CODE, END_M_CODE, formula_boundary};

/// Largest depth that `show_box` displays. The book limits it by the free space
/// in the string pool; here it keeps the recursion of `show_node_list` small.
const MAX_SHOWN_DEPTH: i32 = 500;

/// The half of a word that holds the pointer to a list.
#[derive(Clone, Copy)]
enum Field {
    Info(Ptr),
    Link(Ptr),
}

impl Engine {
    /// 174
    pub fn short_display(&mut self, p: i32) {
        let mut p = p;
        while p > MEM_BOT {
            if self.is_char_node(p) {
                if p <= self.mem_end {
                    let f = self.font(p);
                    if f != self.font_in_short_display {
                        self.print_font_identifier(f);
                        self.print_s(" ");
                        self.font_in_short_display = f;
                    }
                    self.print_character(self.character(p));
                }
            } else {
                // 175
                match self.type_(p) {
                    #[cfg(feature = "opentype")]
                    WHATSIT_NODE if self.subtype(p) == crate::nativeword::NATIVE_WORD => {
                        self.display_native_word(p, true);
                    }
                    HLIST_NODE | VLIST_NODE | INS_NODE | WHATSIT_NODE | MARK_NODE | ADJUST_NODE
                    | UNSET_NODE => self.print_s("[]"),
                    RULE_NODE => self.print_s("|"),
                    GLUE_NODE => {
                        if self.glue_ptr(p) != ZERO_GLUE {
                            self.print_s(" ");
                        }
                    }
                    MATH_NODE => {
                        let formula = formula_boundary(self.subtype(p)).is_some();
                        self.print_s(if formula { "$" } else { "[]" });
                    }
                    LIGATURE_NODE => self.short_display(self.lig_ptr(p)),
                    DISC_NODE => {
                        self.short_display(self.pre_break(p));
                        self.short_display(self.post_break(p));
                        for _ in 0..self.replace_count(p) {
                            if self.link(p) != NULL {
                                p = self.link(p);
                            }
                        }
                    }
                    _ => {}
                }
            }
            p = self.link(p);
        }
    }

    /// The font part that sections 174 and 176 have in common.
    fn print_font_identifier(&mut self, f: i32) {
        if !(FONT_BASE..=FONT_MAX).contains(&f) {
            self.print_s("*");
        } else {
            // 267
            self.print_esc_num(self.font_id_text(f));
            if self.config.extended {
                self.print_font_details(f);
            }
        }
    }

    /// 176
    pub fn print_font_and_char(&mut self, p: i32) {
        if p > self.mem_end {
            self.print_esc("CLOBBERED.");
        } else {
            self.print_font_identifier(self.font(p));
            self.print_s(" ");
            self.print_character(self.character(p));
        }
    }

    /// 176
    pub fn print_mark(&mut self, p: i32) {
        self.print_s("{");
        if p < HI_BASE || p > self.mem_end {
            self.print_esc("CLOBBERED.");
        } else {
            self.show_token_list(self.link(p), NULL, self.config.max_print_line - 10);
        }
        self.print_s("}");
    }

    /// 176
    pub fn print_rule_dimen(&mut self, d: i32) {
        if d == NULL_FLAG {
            self.print_s("*");
        } else {
            self.print_scaled(d);
        }
    }

    /// 177: an empty `s` stands for string number 0 of the book.
    pub fn print_glue(&mut self, d: i32, order: i32, s: &str) {
        self.print_scaled(d);
        if !(NORMAL..=FILLL).contains(&order) {
            self.print_s("foul");
        } else if order > NORMAL {
            self.print_s("fil");
            for _ in FIL..order {
                self.print_s("l");
            }
        } else {
            self.print_s(s);
        }
    }

    /// 178
    pub fn print_spec(&mut self, p: i32, s: &str) {
        if p < MEM_BOT || p >= self.lo_mem_max {
            self.print_s("*");
        } else {
            self.print_scaled(self.width(p));
            self.print_s(s);
            if self.stretch(p) != 0 {
                self.print_s(" plus ");
                self.print_glue(self.stretch(p), self.stretch_order(p), s);
            }
            if self.shrink(p) != 0 {
                self.print_s(" minus ");
                self.print_glue(self.shrink(p), self.shrink_order(p), s);
            }
        }
    }

    /// 691
    pub fn print_fam_and_char(&mut self, p: i32) {
        self.print_esc("fam");
        self.print_int(self.fam(p));
        self.print_s(" ");
        self.print_character(self.character(p));
    }

    /// 691
    pub fn print_delimiter(&mut self, p: i32) {
        let small = self.small_fam(p) * 256 + self.small_char(p);
        let large = self.large_fam(p) * 256 + self.large_char(p);
        let a = small.wrapping_mul(0x1000).wrapping_add(large);
        if a < 0 {
            self.print_int(a);
        } else {
            self.print_hex(a);
        }
    }

    /// 692
    pub fn print_subsidiary_data(&mut self, p: i32, c: i32) {
        if self.cur_length() >= self.depth_threshold {
            if self.math_type(p) != EMPTY {
                self.print_s(" []");
            }
        } else {
            self.append_char(c);
            self.temp_ptr = p;
            match self.math_type(p) {
                MATH_CHAR => {
                    self.print_ln();
                    self.print_current_string();
                    self.print_fam_and_char(p);
                }
                SUB_BOX => self.show_info(),
                SUB_MLIST => {
                    if self.info(p) == NULL {
                        self.print_ln();
                        self.print_current_string();
                        self.print_s("{}");
                    } else {
                        self.show_info();
                    }
                }
                _ => {}
            }
            self.flush_char();
        }
    }

    /// 694
    pub fn print_style(&mut self, c: i32) {
        match c / 2 {
            0 => self.print_esc("displaystyle"),
            1 => self.print_esc("textstyle"),
            2 => self.print_esc("scriptstyle"),
            3 => self.print_esc("scriptscriptstyle"),
            _ => self.print_s("Unknown style!"),
        }
    }

    /// 180: `node_list_display`, also with another character than "." in front.
    fn show_sublist(&mut self, c: u8, p: Ptr) {
        self.append_char(i32::from(c));
        self.show_node_list(p);
        self.flush_char();
    }

    /// 182
    pub fn show_node_list(&mut self, p: i32) {
        let mut p = p;
        if self.cur_length() > self.depth_threshold {
            if p > NULL {
                self.print_s(" []");
            }
            return;
        }
        let mut n = 0;
        while p > MEM_BOT {
            self.print_ln();
            self.print_current_string();
            if p > self.mem_end {
                self.print_s("Bad link, display aborted.");
                return;
            }
            n += 1;
            if n > self.breadth_max {
                self.print_s("etc.");
                return;
            }
            self.display_node(p);
            p = self.link(p);
        }
    }

    /// 183
    fn display_node(&mut self, p: Ptr) {
        if self.is_char_node(p) {
            self.print_font_and_char(p);
            return;
        }
        match self.type_(p) {
            HLIST_NODE | VLIST_NODE | UNSET_NODE => self.display_box(p),
            RULE_NODE => {
                // 187
                self.print_esc("rule(");
                self.print_rule_dimen(self.height(p));
                self.print_s("+");
                self.print_rule_dimen(self.depth(p));
                self.print_s(")x");
                self.print_rule_dimen(self.width(p));
            }
            INS_NODE => {
                // 188
                self.print_esc("insert");
                self.print_int(self.subtype(p));
                self.print_s(", natural size ");
                self.print_scaled(self.height(p));
                self.print_s("; split(");
                self.print_spec(self.split_top_ptr(p), "");
                self.print_s(",");
                self.print_scaled(self.depth(p));
                self.print_s("); float cost ");
                self.print_int(self.float_cost(p));
                self.show_sublist(b'.', self.ins_ptr(p));
            }
            WHATSIT_NODE => self.display_whatsit(p),
            GLUE_NODE => self.display_glue(p),
            KERN_NODE => {
                // 191
                if self.subtype(p) != MU_GLUE {
                    self.print_esc("kern");
                    if self.subtype(p) != NORMAL && !self.is_margin_kern(p) {
                        self.print_s(" ");
                    }
                    self.print_scaled(self.width(p));
                    match self.subtype(p) {
                        ACC_KERN => self.print_s(" (for accent)"),
                        AUTO_KERN => self.print_s(" (for \\pdfprependkern/\\pdfappendkern)"),
                        MARGIN_KERN_NODE if self.is_right_margin_kern(p) => {
                            self.print_s(" (right margin)");
                        }
                        MARGIN_KERN_NODE => self.print_s(" (left margin)"),
                        _ => {}
                    }
                } else {
                    self.print_esc("mkern");
                    self.print_scaled(self.width(p));
                    self.print_s("mu");
                }
            }
            MATH_NODE => {
                // 192
                self.print_esc(match self.subtype(p) {
                    BEFORE => "mathon",
                    BEGIN_M_CODE => "beginM",
                    END_M_CODE => "endM",
                    BEGIN_L_CODE => "beginL",
                    END_L_CODE => "endL",
                    BEGIN_R_CODE => "beginR",
                    END_R_CODE => "endR",
                    _ => "mathoff",
                });
                if self.width(p) != 0 {
                    self.print_s(", surrounded ");
                    self.print_scaled(self.width(p));
                }
            }
            LIGATURE_NODE => {
                // 193
                self.print_font_and_char(self.lig_char(p));
                self.print_s(" (ligature ");
                if self.subtype(p) > 1 {
                    self.print_s("|");
                }
                self.font_in_short_display = self.font(self.lig_char(p));
                self.short_display(self.lig_ptr(p));
                if self.subtype(p) % 2 != 0 {
                    self.print_s("|");
                }
                self.print_s(")");
            }
            PENALTY_NODE => {
                // 194
                self.print_esc("penalty ");
                self.print_int(self.penalty(p));
            }
            DISC_NODE => {
                // 195
                self.print_esc("discretionary");
                if self.replace_count(p) > 0 {
                    self.print_s(" replacing ");
                    self.print_int(self.replace_count(p));
                }
                self.show_sublist(b'.', self.pre_break(p));
                self.show_sublist(b'|', self.post_break(p));
            }
            MARK_NODE => {
                // 196
                self.print_esc("mark");
                if self.mark_class(p) != 0 {
                    self.print_char(i32::from(b's'));
                    self.print_int(self.mark_class(p));
                }
                self.print_mark(self.mark_ptr(p));
            }
            ADJUST_NODE => {
                // 197
                self.print_esc("vadjust");
                self.show_sublist(b'.', self.adjust_ptr(p));
            }
            // 690
            STYLE_NODE => self.print_style(self.subtype(p)),
            CHOICE_NODE => {
                // 695
                self.print_esc("mathchoice");
                self.show_sublist(b'D', self.display_mlist(p));
                self.show_sublist(b'T', self.text_mlist(p));
                self.show_sublist(b'S', self.script_mlist(p));
                self.show_sublist(b's', self.script_script_mlist(p));
            }
            FRACTION_NOAD => self.display_fraction_noad(p),
            ORD_NOAD..=RIGHT_NOAD => self.display_normal_noad(p),
            _ => self.print_s("Unknown node type!"),
        }
    }

    /// 184
    fn display_box(&mut self, p: Ptr) {
        match self.type_(p) {
            HLIST_NODE => self.print_esc("h"),
            VLIST_NODE => self.print_esc("v"),
            _ => self.print_esc("unset"),
        }
        self.print_s("box(");
        self.print_scaled(self.height(p));
        self.print_s("+");
        self.print_scaled(self.depth(p));
        self.print_s(")x");
        self.print_scaled(self.width(p));
        if self.type_(p) == UNSET_NODE {
            // 185
            if self.span_count(p) != MIN_QUARTERWORD {
                self.print_s(" (");
                self.print_int(self.span_count(p) + 1);
                self.print_s(" columns)");
            }
            if self.glue_stretch(p) != 0 {
                self.print_s(", stretch ");
                self.print_glue(self.glue_stretch(p), self.glue_order(p), "");
            }
            if self.glue_shrink(p) != 0 {
                self.print_s(", shrink ");
                self.print_glue(self.glue_shrink(p), self.glue_sign(p), "");
            }
        } else {
            // 186: a glue ratio is always a proper number here, so there is no "?.?".
            let g = self.glue_set(p);
            if g != 0.0 && self.glue_sign(p) != NORMAL {
                self.print_s(", glue set ");
                if self.glue_sign(p) == SHRINKING {
                    self.print_s("- ");
                }
                if g.abs() > 20000.0 {
                    if g > 0.0 {
                        self.print_s(">");
                    } else {
                        self.print_s("< -");
                    }
                    self.print_glue(20000 * UNITY, self.glue_order(p), "");
                } else {
                    let ratio = (f64::from(UNITY) * g).round() as i32;
                    self.print_glue(ratio, self.glue_order(p), "");
                }
            }
            if self.shift_amount(p) != 0 {
                self.print_s(", shifted ");
                self.print_scaled(self.shift_amount(p));
            }
            if self.config.extended && self.subtype(p) == DISPLAY_BOX {
                self.print_s(", display");
            }
        }
        self.show_sublist(b'.', self.list_ptr(p));
    }

    /// 189
    fn display_glue(&mut self, p: Ptr) {
        if self.subtype(p) >= A_LEADERS {
            // 190
            self.print_esc("");
            if self.subtype(p) == C_LEADERS {
                self.print_s("c");
            } else if self.subtype(p) == X_LEADERS {
                self.print_s("x");
            }
            self.print_s("leaders ");
            self.print_spec(self.glue_ptr(p), "");
            self.show_sublist(b'.', self.leader_ptr(p));
            return;
        }
        self.print_esc("glue");
        if self.subtype(p) != NORMAL {
            self.print_s("(");
            if self.subtype(p) < COND_MATH_GLUE {
                self.print_skip_param(self.subtype(p) - 1);
            } else if self.subtype(p) == COND_MATH_GLUE {
                self.print_esc("nonscript");
            } else {
                self.print_esc("mskip");
            }
            self.print_s(")");
        }
        if self.subtype(p) != COND_MATH_GLUE {
            self.print_s(" ");
            if self.subtype(p) < COND_MATH_GLUE {
                self.print_spec(self.glue_ptr(p), "");
            } else {
                self.print_spec(self.glue_ptr(p), "mu");
            }
        }
    }

    /// 696
    fn display_normal_noad(&mut self, p: Ptr) {
        match self.type_(p) {
            ORD_NOAD => self.print_esc("mathord"),
            OP_NOAD => self.print_esc("mathop"),
            BIN_NOAD => self.print_esc("mathbin"),
            REL_NOAD => self.print_esc("mathrel"),
            OPEN_NOAD => self.print_esc("mathopen"),
            CLOSE_NOAD => self.print_esc("mathclose"),
            PUNCT_NOAD => self.print_esc("mathpunct"),
            INNER_NOAD => self.print_esc("mathinner"),
            OVER_NOAD => self.print_esc("overline"),
            UNDER_NOAD => self.print_esc("underline"),
            VCENTER_NOAD => self.print_esc("vcenter"),
            RADICAL_NOAD => {
                self.print_esc("radical");
                self.print_delimiter(self.left_delimiter(p));
            }
            ACCENT_NOAD => {
                self.print_esc("accent");
                self.print_fam_and_char(self.accent_chr(p));
            }
            LEFT_NOAD => {
                self.print_esc("left");
                self.print_delimiter(self.nucleus(p));
            }
            RIGHT_NOAD => {
                self.print_esc(if self.subtype(p) == MIDDLE_NOAD {
                    "middle"
                } else {
                    "right"
                });
                self.print_delimiter(self.nucleus(p));
            }
            _ => {}
        }
        if self.subtype(p) != NORMAL && self.type_(p) < LEFT_NOAD {
            if self.subtype(p) == LIMITS {
                self.print_esc("limits");
            } else {
                self.print_esc("nolimits");
            }
        }
        if self.type_(p) < LEFT_NOAD {
            self.print_subsidiary_data(self.nucleus(p), i32::from(b'.'));
        }
        self.print_subsidiary_data(self.supscr(p), i32::from(b'^'));
        self.print_subsidiary_data(self.subscr(p), i32::from(b'_'));
    }

    /// 697
    fn display_fraction_noad(&mut self, p: Ptr) {
        self.print_esc("fraction, thickness ");
        if self.thickness(p) == DEFAULT_CODE {
            self.print_s("= default");
        } else {
            self.print_scaled(self.thickness(p));
        }
        if self.is_visible_delimiter(self.left_delimiter(p)) {
            self.print_s(", left-delimiter ");
            self.print_delimiter(self.left_delimiter(p));
        }
        if self.is_visible_delimiter(self.right_delimiter(p)) {
            self.print_s(", right-delimiter ");
            self.print_delimiter(self.right_delimiter(p));
        }
        self.print_subsidiary_data(self.numerator(p), i32::from(b'\\'));
        self.print_subsidiary_data(self.denominator(p), i32::from(b'/'));
    }

    fn is_visible_delimiter(&self, d: Ptr) -> bool {
        self.small_fam(d) != 0
            || self.small_char(d) != MIN_QUARTERWORD
            || self.large_fam(d) != 0
            || self.large_char(d) != MIN_QUARTERWORD
    }

    /// 1356
    fn display_whatsit(&mut self, p: Ptr) {
        match self.subtype(p) {
            #[cfg(feature = "opentype")]
            crate::nativeword::NATIVE_WORD => self.display_native_word(p, false),
            OPEN_NODE => {
                self.print_write_whatsit("openout", p);
                self.print_s("=");
                self.print_file_name(self.open_name(p), self.open_area(p), self.open_ext(p));
            }
            #[cfg(feature = "luatex")]
            WRITE_NODE if self.write_stream(p) == crate::luatex::LATE_STREAM => {
                self.print_esc("latelua");
                self.print_mark(self.write_tokens(p));
            }
            WRITE_NODE => {
                self.print_write_whatsit("write", p);
                self.print_mark(self.write_tokens(p));
            }
            CLOSE_NODE => self.print_write_whatsit("closeout", p),
            SPECIAL_NODE => {
                self.print_esc("special");
                self.print_mark(self.write_tokens(p));
            }
            LANGUAGE_NODE => {
                self.print_esc("setlanguage");
                self.print_int(self.what_lang(p));
                self.print_s(" (hyphenmin ");
                self.print_int(self.what_lhm(p));
                self.print_s(",");
                self.print_int(self.what_rhm(p));
                self.print_s(")");
            }
            subtype if is_pdf_node(subtype) => self.print_pdf_whatsit(p),
            _ => self.print_s("whatsit?"),
        }
    }

    #[cfg(feature = "opentype")]
    fn display_native_word(&mut self, p: Ptr, short: bool) {
        let Some(word) = self.native_word(p).cloned() else {
            return;
        };
        if short && word.text.is_empty() {
            self.print_s("[]");
            return;
        }
        if !short || self.font_in_short_display != word.font {
            self.print_font_identifier(word.font);
            self.print_s(" ");
            if short {
                self.font_in_short_display = word.font;
            }
        }
        if word.text.is_empty() {
            self.print_s("glyph#");
            self.print_int(i32::from(word.glyphs[0].id));
        } else if let Some(font) = self.fnt(word.font).native.clone() {
            for c in font.mapped_text(&word.text).chars() {
                self.print_character(c as i32);
            }
        }
    }

    /// 198
    pub fn show_box(&mut self, p: i32) {
        // 236
        self.depth_threshold = self.show_box_depth();
        self.breadth_max = self.show_box_breadth();
        if self.breadth_max <= 0 {
            self.breadth_max = 5;
        }
        if self.depth_threshold > MAX_SHOWN_DEPTH {
            self.depth_threshold = MAX_SHOWN_DEPTH;
        }
        self.show_node_list(p);
        self.print_ln();
    }

    /// 200
    pub fn delete_token_ref(&mut self, p: i32) {
        if self.token_ref_count(p) == NULL {
            self.flush_list(p);
        } else {
            self.set_token_ref_count(p, self.token_ref_count(p) - 1);
        }
    }

    /// 201
    pub fn delete_glue_ref(&mut self, p: i32) {
        if self.glue_ref_count(p) == NULL {
            self.free_node(p, GLUE_SPEC_SIZE);
        } else {
            self.set_glue_ref_count(p, self.glue_ref_count(p) - 1);
        }
    }

    /// 202
    pub fn flush_node_list(&mut self, p: i32) {
        let mut p = p;
        let mut sublists = Vec::new();
        loop {
            while p != NULL {
                let q = self.link(p);
                if self.is_char_node(p) {
                    self.free_avail(p);
                } else {
                    self.flush_node(p, &mut sublists);
                }
                p = q;
            }
            match sublists.pop() {
                Some(list) => p = list,
                None => return,
            }
        }
    }

    /// Frees one node; its sublists are added to `sublists`.
    fn flush_node(&mut self, p: Ptr, sublists: &mut Vec<Ptr>) {
        let size = match self.type_(p) {
            HLIST_NODE | VLIST_NODE | UNSET_NODE => {
                sublists.push(self.list_ptr(p));
                BOX_NODE_SIZE
            }
            RULE_NODE => RULE_NODE_SIZE,
            INS_NODE => {
                sublists.push(self.ins_ptr(p));
                self.delete_glue_ref(self.split_top_ptr(p));
                INS_NODE_SIZE
            }
            WHATSIT_NODE => match self.subtype(p) {
                // 1358
                #[cfg(feature = "opentype")]
                crate::nativeword::NATIVE_WORD => crate::nativeword::WORD_SIZE,
                OPEN_NODE => OPEN_NODE_SIZE,
                WRITE_NODE | SPECIAL_NODE => {
                    self.delete_token_ref(self.write_tokens(p));
                    WRITE_NODE_SIZE
                }
                CLOSE_NODE | LANGUAGE_NODE => SMALL_NODE_SIZE,
                subtype if is_pdf_node(subtype) => PDF_NODE_SIZE,
                _ => return self.report_confusion("ext3"),
            },
            GLUE_NODE => {
                self.delete_glue_ref(self.glue_ptr(p));
                if self.leader_ptr(p) != NULL {
                    sublists.push(self.leader_ptr(p));
                }
                SMALL_NODE_SIZE
            }
            KERN_NODE | MATH_NODE | PENALTY_NODE => SMALL_NODE_SIZE,
            LIGATURE_NODE => {
                sublists.push(self.lig_ptr(p));
                SMALL_NODE_SIZE
            }
            MARK_NODE => {
                self.delete_token_ref(self.mark_ptr(p));
                SMALL_NODE_SIZE
            }
            DISC_NODE => {
                sublists.extend([self.pre_break(p), self.post_break(p)]);
                SMALL_NODE_SIZE
            }
            ADJUST_NODE => {
                sublists.push(self.adjust_ptr(p));
                SMALL_NODE_SIZE
            }
            // 698
            STYLE_NODE => STYLE_NODE_SIZE,
            CHOICE_NODE => {
                sublists.extend([
                    self.display_mlist(p),
                    self.text_mlist(p),
                    self.script_mlist(p),
                    self.script_script_mlist(p),
                ]);
                STYLE_NODE_SIZE
            }
            LEFT_NOAD | RIGHT_NOAD => NOAD_SIZE,
            FRACTION_NOAD => {
                sublists.push(self.info(self.numerator(p)));
                sublists.push(self.info(self.denominator(p)));
                FRACTION_NOAD_SIZE
            }
            ORD_NOAD..LEFT_NOAD => {
                for field in [self.nucleus(p), self.supscr(p), self.subscr(p)] {
                    if self.math_type(field) >= SUB_BOX {
                        sublists.push(self.info(field));
                    }
                }
                match self.type_(p) {
                    RADICAL_NOAD => RADICAL_NOAD_SIZE,
                    ACCENT_NOAD => ACCENT_NOAD_SIZE,
                    _ => NOAD_SIZE,
                }
            }
            _ => return self.report_confusion("flushing"),
        };
        self.free_node(p, size);
    }

    /// `confusion` for procedures that cannot stop the job: the message appears
    /// and the damaged node is left out.
    fn report_confusion(&mut self, s: &str) {
        let _ = self.confusion::<()>(s);
    }

    /// 204
    pub fn copy_node_list(&mut self, p: i32) -> i32 {
        let h = self.get_avail();
        let mut sublists = vec![(Field::Link(h), p)];
        while let Some((mut field, mut p)) = sublists.pop() {
            while p != NULL {
                let r = self.copy_node(p, &mut sublists);
                if r != NULL {
                    self.store_sublist(field, r);
                    field = Field::Link(r);
                }
                p = self.link(p);
            }
            self.store_sublist(field, NULL);
        }
        let q = self.link(h);
        self.free_avail(h);
        q
    }

    fn store_sublist(&mut self, field: Field, p: Ptr) {
        match field {
            Field::Info(q) => self.set_info(q, p),
            Field::Link(q) => self.set_link(q, p),
        }
    }

    /// 205, 206: copies all words of the node; the pointers to sublists are
    /// replaced later, when the entries added to `sublists` are worked off.
    /// Returns `NULL` for a node that cannot be copied.
    fn copy_node(&mut self, p: Ptr, sublists: &mut Vec<(Field, Ptr)>) -> Ptr {
        if self.is_char_node(p) {
            let r = self.get_avail();
            self.copy_word(r, p);
            return r;
        }
        let size = match self.type_(p) {
            HLIST_NODE | VLIST_NODE | UNSET_NODE => BOX_NODE_SIZE,
            RULE_NODE => RULE_NODE_SIZE,
            INS_NODE => {
                self.add_glue_ref(self.split_top_ptr(p));
                INS_NODE_SIZE
            }
            WHATSIT_NODE => match self.subtype(p) {
                // 1357
                #[cfg(feature = "opentype")]
                crate::nativeword::NATIVE_WORD => crate::nativeword::WORD_SIZE,
                OPEN_NODE => OPEN_NODE_SIZE,
                WRITE_NODE | SPECIAL_NODE => {
                    self.add_token_ref(self.write_tokens(p));
                    WRITE_NODE_SIZE
                }
                CLOSE_NODE | LANGUAGE_NODE => SMALL_NODE_SIZE,
                subtype if is_pdf_node(subtype) => PDF_NODE_SIZE,
                _ => {
                    self.report_confusion("ext2");
                    return NULL;
                }
            },
            GLUE_NODE => {
                self.add_glue_ref(self.glue_ptr(p));
                SMALL_NODE_SIZE
            }
            MARK_NODE => {
                self.add_token_ref(self.mark_ptr(p));
                SMALL_NODE_SIZE
            }
            KERN_NODE | MATH_NODE | PENALTY_NODE | LIGATURE_NODE | DISC_NODE | ADJUST_NODE => {
                SMALL_NODE_SIZE
            }
            _ => {
                self.report_confusion("copying");
                return NULL;
            }
        };
        let r = self.get_node(size);
        for k in 0..size {
            self.copy_word(r + k, p + k);
        }
        match self.type_(p) {
            #[cfg(feature = "opentype")]
            WHATSIT_NODE if self.subtype(p) == crate::nativeword::NATIVE_WORD => {
                self.copy_native_word(p, r);
            }
            HLIST_NODE | VLIST_NODE | UNSET_NODE => {
                sublists.push((Field::Link(r + LIST_OFFSET), self.list_ptr(p)));
            }
            INS_NODE => sublists.push((Field::Info(r + 4), self.ins_ptr(p))),
            GLUE_NODE => sublists.push((Field::Link(r + 1), self.leader_ptr(p))),
            LIGATURE_NODE => sublists.push((Field::Link(r + 1), self.lig_ptr(p))),
            DISC_NODE => {
                sublists.push((Field::Info(r + 1), self.pre_break(p)));
                sublists.push((Field::Link(r + 1), self.post_break(p)));
            }
            ADJUST_NODE => sublists.push((Field::Info(r + 1), self.adjust_ptr(p))),
            _ => {}
        }
        r
    }

    /// 693
    pub fn show_info(&mut self) {
        self.show_node_list(self.info(self.temp_ptr));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An engine with one font `\ip` that prints to the terminal.
    fn engine() -> Box<Engine> {
        let mut e = Engine::blank(Config::default(), None);
        e.get_strings_started();
        e.init_static_memory();
        for c in *b"ip" {
            e.append_char(i32::from(c));
        }
        let name = e.make_string();
        e.set_cs_text(FONT_ID_BASE + 1, name);
        e.set_int_par(NEW_LINE_CHAR_CODE, -1);
        e.set_int_par(ESCAPE_CHAR_CODE, i32::from(b'\\'));
        e.set_int_par(SHOW_BOX_BREADTH_CODE, 100);
        e.set_int_par(SHOW_BOX_DEPTH_CODE, i32::MAX);
        e.selector = TERM_ONLY;
        e
    }

    fn character(e: &mut Engine, c: u8) -> Ptr {
        let p = e.get_avail();
        e.set_font(p, 1);
        e.set_character(p, i32::from(c));
        p
    }

    fn chain(e: &mut Engine, nodes: &[Ptr]) -> Ptr {
        for pair in nodes.windows(2) {
            e.set_link(pair[0], pair[1]);
        }
        nodes[0]
    }

    fn boxed(e: &mut Engine, list: Ptr) -> Ptr {
        let b = e.new_null_box();
        e.set_list_ptr(b, list);
        b
    }

    /// A box with one node of nearly every kind that hlists can contain.
    fn sample(e: &mut Engine) -> Ptr {
        let a = character(e, b'a');
        e.set_origin(a, 77);
        let f = character(e, b'f');
        let i = character(e, b'i');
        chain(e, &[f, i]);
        let lig = e.new_ligature(1, 12, f);
        e.set_subtype(lig, 1);
        let disc = e.new_disc();
        let hyphen = character(e, b'-');
        let inner = character(e, b'z');
        e.set_pre_break(disc, hyphen);
        e.set_post_break(disc, inner);
        e.set_replace_count(disc, 1);
        let kern = e.new_kern(-UNITY);
        e.set_subtype(kern, ACC_KERN);
        let glue = e.new_glue(SS_GLUE);
        let leaders = e.new_glue(FIL_GLUE);
        e.set_subtype(leaders, C_LEADERS);
        let rule = e.new_rule();
        e.set_width(rule, UNITY);
        e.set_leader_ptr(leaders, rule);
        let math = e.new_math(UNITY / 2, BEFORE);
        let ins = e.get_node(INS_NODE_SIZE);
        e.set_type(ins, INS_NODE);
        e.set_subtype(ins, 200);
        e.set_height(ins, UNITY);
        e.set_depth(ins, 0);
        e.set_float_cost(ins, 100);
        e.set_split_top_ptr(ins, ZERO_GLUE);
        e.add_glue_ref(ZERO_GLUE);
        let penalty = e.new_penalty(-7);
        e.set_ins_ptr(ins, penalty);
        let adjust = e.get_node(SMALL_NODE_SIZE);
        e.set_type(adjust, ADJUST_NODE);
        e.set_subtype(adjust, 0);
        let penalty = e.new_penalty(8);
        e.set_adjust_ptr(adjust, penalty);
        let nested = boxed(e, NULL);
        e.set_shift_amount(nested, UNITY);
        let list = chain(
            e,
            &[a, lig, disc, kern, glue, leaders, math, ins, adjust, nested],
        );
        let b = boxed(e, list);
        e.set_type(b, VLIST_NODE);
        e.set_glue_sign(b, SHRINKING);
        e.set_glue_order(b, FILL);
        e.set_glue_set(b, 0.25);
        b
    }

    const SHOWN: &str = "
\\vbox(0.0+0.0)x0.0, glue set - 0.25fill
.\\ip a
.\\ip ^^L (ligature fi|)
.\\discretionary replacing 1
..\\ip -
.|\\ip z
.\\kern -1.0 (for accent)
.\\glue 0.0 plus 1.0fil minus 1.0fil
.\\cleaders 0.0 plus 1.0fil
..\\rule(*+*)x1.0
.\\mathon, surrounded 0.5
.\\insert200, natural size 1.0; split(0.0,0.0); float cost 100
..\\penalty -7
.\\vadjust
..\\penalty 8
.\\hbox(0.0+0.0)x0.0, shifted 1.0
";

    fn shown(e: &mut Engine, p: Ptr) -> String {
        e.term_out.clear();
        e.term_offset = 0;
        e.show_box(p);
        String::from_utf8(e.term_out.clone()).unwrap()
    }

    #[test]
    fn node_lists_are_shown_copied_and_destroyed() {
        let mut e = engine();
        let used = (e.var_used, e.dyn_used);
        let b = sample(&mut e);
        assert_eq!(shown(&mut e, b), SHOWN);
        assert_eq!(e.cur_length(), 0);

        let sizes = (e.var_used - used.0, e.dyn_used - used.1);
        let copy = e.copy_node_list(b);
        assert_eq!(e.origin(e.list_ptr(copy)), 77);
        let full = (used.0 + 2 * sizes.0, used.1 + 2 * sizes.1);
        assert_eq!((e.var_used, e.dyn_used), full);
        assert_eq!(e.glue_ref_count(SS_GLUE), 3);
        e.flush_node_list(b);
        assert_eq!(shown(&mut e, copy), SHOWN);
        e.flush_node_list(copy);
        assert_eq!((e.var_used, e.dyn_used), used);
        assert_eq!(e.glue_ref_count(SS_GLUE), 1);
        assert_eq!(e.glue_ref_count(ZERO_GLUE), 1);
    }

    #[test]
    fn depth_and_breadth_are_limited() {
        let mut e = engine();
        let b = sample(&mut e);
        e.set_int_par(SHOW_BOX_DEPTH_CODE, 0);
        assert_eq!(
            shown(&mut e, b),
            "\n\\vbox(0.0+0.0)x0.0, glue set - 0.25fill []\n"
        );
        e.set_int_par(SHOW_BOX_DEPTH_CODE, 1);
        e.set_int_par(SHOW_BOX_BREADTH_CODE, 1);
        assert_eq!(
            shown(&mut e, b),
            "\n\\vbox(0.0+0.0)x0.0, glue set - 0.25fill\n.\\ip a\n.etc.\n"
        );
        e.term_out.clear();
        e.font_in_short_display = NULL_FONT;
        e.short_display(e.list_ptr(b));
        assert_eq!(e.term_out, b"\\ip afi-z  $[][][]");
    }

    #[test]
    fn deeply_nested_boxes_do_not_exhaust_the_stack() {
        let mut e = engine();
        let used = e.var_used;
        let mut b = NULL;
        for _ in 0..300_000 {
            b = boxed(&mut e, b);
        }
        let copy = e.copy_node_list(b);
        e.flush_node_list(b);
        assert!(shown(&mut e, copy).lines().last().unwrap().ends_with(" []"));
        e.flush_node_list(copy);
        assert_eq!(e.var_used, used);
    }

    #[test]
    fn noads_are_shown_and_destroyed() {
        let mut e = engine();
        let used = (e.var_used, e.dyn_used);
        let noad = |e: &mut Engine, kind: i32, size: i32| {
            let p = e.get_node(size);
            e.set_type(p, kind);
            e.set_subtype(p, NORMAL);
            for k in 1..size {
                e.mem.set(p + k, Word::ZERO);
            }
            p
        };
        let x = noad(&mut e, ORD_NOAD, NOAD_SIZE);
        let nucleus = e.nucleus(x);
        e.set_math_type(nucleus, MATH_CHAR);
        e.set_fam(nucleus, 1);
        e.set_character(nucleus, i32::from(b'x'));
        let sup = e.supscr(x);
        e.set_math_type(sup, SUB_MLIST);

        let fraction = noad(&mut e, FRACTION_NOAD, FRACTION_NOAD_SIZE);
        e.set_thickness(fraction, DEFAULT_CODE);
        let numerator = e.numerator(fraction);
        e.set_math_type(numerator, SUB_MLIST);
        e.set_info(numerator, x);
        let denominator = e.denominator(fraction);
        e.set_math_type(denominator, SUB_MLIST);
        let left = e.left_delimiter(fraction);
        e.mem.set(left, Word::qqqq(2, 0x6A, 3, 0x0C));

        let op = noad(&mut e, OP_NOAD, NOAD_SIZE);
        e.set_subtype(op, LIMITS);
        let radical = noad(&mut e, RADICAL_NOAD, RADICAL_NOAD_SIZE);
        let nucleus = e.nucleus(radical);
        let b = boxed(&mut e, NULL);
        e.set_math_type(nucleus, SUB_BOX);
        e.set_info(nucleus, b);
        let choice = noad(&mut e, CHOICE_NODE, STYLE_NODE_SIZE);
        let style = noad(&mut e, STYLE_NODE, STYLE_NODE_SIZE);
        e.set_subtype(style, SCRIPT_STYLE);
        e.set_script_mlist(choice, style);
        let list = chain(&mut e, &[fraction, op, radical, choice]);

        assert_eq!(
            shown(&mut e, list),
            "
\\fraction, thickness = default, left-delimiter \"26A30C
\\\\mathord
\\.\\fam1 x
\\^{}
/{}
\\mathop\\limits
\\radical\"0
.\\hbox(0.0+0.0)x0.0
\\mathchoice
S\\scriptstyle
"
        );
        e.flush_node_list(list);
        assert_eq!((e.var_used, e.dyn_used), used);
    }
}
