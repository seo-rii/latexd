//! Building math lists: the commands of math mode, and what happens at the end
//! of a formula in text or of a display.

use crate::constants::*;
use crate::extcodes::*;
use crate::state::*;
use crate::xetexcodes::{EXTENDED_DELIMITER, UNICODE_MATH_FIELDS};

/// A math code of this size stands for an active character (1151, 1155).
pub(crate) const ACTIVE_MATH_CODE: i32 = 0o100000;

/// Flags in the subtype of a Unicode accent noad.
pub(crate) const FIXED_ACCENT: i32 = 1;
#[cfg(feature = "opentype")]
pub(crate) const BOTTOM_ACCENT: i32 = 2;

impl Engine {
    // 1136
    pub fn push_math(&mut self, c: i32) -> R {
        self.push_nest()?;
        self.cur_list.mode = -MMODE;
        self.cur_list.incompleat_noad = NULL;
        self.new_save_level(c)
    }

    // 1138
    pub fn init_math(&mut self) -> R {
        self.get_token()?;
        if self.cur_cmd == MATH_SHIFT && self.cur_list.mode > 0 {
            // 1145
            let w;
            let mut direction = 0;
            if self.cur_list.head == self.cur_list.tail {
                let segments = self.cur_list.open_segments;
                self.pop_nest();
                self.cur_list.open_segments = segments;
                direction = self.direction_before_display();
                w = -MAX_DIMEN;
            } else {
                self.line_break(true)?;
                if self.config.extended {
                    self.keep_line_frame();
                    direction = self.direction_before_display();
                }
                w = self.natural_width_of_last_line(direction);
            }
            let (l, s) = self.display_line_dimensions();
            self.push_math(MATH_SHIFT_GROUP)?;
            self.cur_list.mode = MMODE;
            self.eq_word_define(INT_BASE + CUR_FAM_CODE, -1)?;
            self.eq_word_define(DIMEN_BASE + PRE_DISPLAY_SIZE_CODE, w)?;
            if self.config.extended {
                self.eq_word_define(INT_BASE + PRE_DISPLAY_DIRECTION_CODE, direction)?;
            }
            self.eq_word_define(DIMEN_BASE + DISPLAY_WIDTH_CODE, l)?;
            self.eq_word_define(DIMEN_BASE + DISPLAY_INDENT_CODE, s)?;
            if self.every_display() != NULL {
                self.begin_token_list(self.every_display(), EVERY_DISPLAY_TEXT)?;
            }
            if self.nest.len() == 1 {
                self.build_page()?;
            }
        } else {
            self.back_input()?;
            self.enter_ordinary_math()?;
        }
        Ok(())
    }

    // 1139
    fn enter_ordinary_math(&mut self) -> R {
        self.push_math(MATH_SHIFT_GROUP)?;
        self.eq_word_define(INT_BASE + CUR_FAM_CODE, -1)?;
        if self.every_math() != NULL {
            self.begin_token_list(self.every_math(), EVERY_MATH_TEXT)?;
        }
        Ok(())
    }

    // 1142
    pub fn start_eq_no(&mut self) -> R {
        self.set_saved(0, self.cur_chr);
        self.save_ptr += 1;
        self.enter_ordinary_math()
    }

    // 1146
    /// The new `pre_display_size`: how far the characters of `just_box` extend to
    /// the right, plus two ems. `MAX_DIMEN` when stretched glue comes before them.
    /// In right-to-left text (a negative `direction`) the characters are seen from
    /// the right edge of the line, whose position is subtracted. If TeX--XeT has
    /// been switched off, the place of such text is not known.
    fn natural_width_of_last_line(&self, direction: i32) -> Scaled {
        let just_box = self.just_box;
        if self.config.extended
            && !self.directions_enabled()
            && (direction < 0 || self.has_directions(just_box))
        {
            return MAX_DIMEN;
        }
        let mut v = 2 * self.quad(self.cur_font());
        if direction < 0 {
            v -= self.shift_amount(just_box) + self.width(just_box);
        } else {
            v += self.shift_amount(just_box);
        }
        let mut w = -MAX_DIMEN;
        for p in self.visible_order(self.list_ptr(just_box), direction < 0) {
            // 1147
            let mut found = true;
            let d;
            if self.is_char_node(p) {
                d = self.display_char_width(p);
            } else {
                match self.type_(p) {
                    HLIST_NODE | VLIST_NODE | RULE_NODE => d = self.width(p),
                    #[cfg(feature = "opentype")]
                    WHATSIT_NODE if self.subtype(p) == crate::nativeword::NATIVE_WORD => {
                        d = self.width(p);
                    }
                    LIGATURE_NODE => d = self.display_char_width(self.lig_char(p)),
                    KERN_NODE | MATH_NODE => {
                        d = self.width(p);
                        found = false;
                    }
                    GLUE_NODE => {
                        // 1148
                        let q = self.glue_ptr(p);
                        d = self.width(q);
                        let order = self.glue_order(just_box);
                        if self.glue_sign(just_box) == STRETCHING {
                            if order == self.stretch_order(q) && self.stretch(q) != 0 {
                                v = MAX_DIMEN;
                            }
                        } else if self.glue_sign(just_box) == SHRINKING
                            && order == self.shrink_order(q)
                            && self.shrink(q) != 0
                        {
                            v = MAX_DIMEN;
                        }
                        found = self.subtype(p) >= A_LEADERS;
                    }
                    // Other whatsits contribute no visible character.
                    _ => {
                        d = 0;
                        found = false;
                    }
                }
            }
            if v < MAX_DIMEN {
                v += d;
                if found {
                    w = v;
                }
            } else if found {
                w = MAX_DIMEN;
                break;
            }
        }
        w
    }

    /// Width of the character with the font and character fields at `p`.
    fn display_char_width(&self, p: Ptr) -> Scaled {
        let f = self.font(p);
        self.char_width(f, self.char_info(f, self.character(p)))
    }

    // 1149
    /// Length and shift amount of the display lines.
    fn display_line_dimensions(&self) -> (Scaled, Scaled) {
        let prev_graf = self.cur_list.prev_graf;
        if self.par_shape_ptr() == NULL {
            let hang_indent = self.hang_indent();
            let hang_after = self.hang_after();
            if hang_indent != 0
                && ((hang_after >= 0 && prev_graf + 2 > hang_after) || prev_graf + 1 < -hang_after)
            {
                let l = self.hsize() - hang_indent.abs();
                let s = if hang_indent > 0 { hang_indent } else { 0 };
                (l, s)
            } else {
                (self.hsize(), 0)
            }
        } else {
            let n = self.info(self.par_shape_ptr());
            let p = if prev_graf + 2 >= n {
                self.par_shape_ptr() + 2 * n
            } else {
                self.par_shape_ptr() + 2 * (prev_graf + 2)
            };
            (self.mem_sc(p), self.mem_sc(p - 1))
        }
    }

    /// `fam_in_range` (1151)
    fn fam_in_range(&self) -> bool {
        (0..if self.unicode { 256 } else { 16 }).contains(&self.cur_fam())
    }

    // 1151
    pub fn scan_math(&mut self, p: Ptr) -> R {
        let c;
        let mut org;
        'restart: loop {
            self.next_math_token()?;
            org = self.cur_org;
            // A character number becomes a `char_given` command (`goto reswitch`).
            if self.cur_cmd == CHAR_NUM {
                self.scan_char_num()?;
                self.cur_chr = self.cur_val;
                self.cur_cmd = CHAR_GIVEN;
            }
            match self.cur_cmd {
                LETTER | OTHER_CHAR | CHAR_GIVEN => {
                    let code = self.math_code(self.cur_chr);
                    if self.unicode && code != crate::xetexcodes::ACTIVE_UMATH {
                        self.set_unicode_field(p, code);
                        self.set_origin(p, org);
                        return Ok(());
                    }
                    if self.unicode || code == ACTIVE_MATH_CODE {
                        self.treat_as_active_character()?;
                        continue 'restart;
                    }
                    c = code;
                }
                MATH_CHAR_NUM | MATH_GIVEN | DELIM_NUM if self.is_umath_character() => {
                    let code = self.umath_character()?;
                    self.set_unicode_field(p, code);
                    self.set_origin(p, org);
                    return Ok(());
                }
                MATH_CHAR_NUM => {
                    self.scan_fifteen_bit_int()?;
                    c = self.cur_val;
                }
                MATH_GIVEN => c = self.cur_chr,
                DELIM_NUM => {
                    self.scan_twenty_seven_bit_int()?;
                    c = self.cur_val / 0o10000;
                }
                _ => {
                    // 1153
                    self.back_input()?;
                    self.scan_left_brace()?;
                    self.set_saved(0, p);
                    self.save_ptr += 1;
                    return self.push_math(MATH_GROUP);
                }
            }
            break;
        }
        self.set_math_type(p, MATH_CHAR);
        self.set_character(p, c % 256);
        if c >= VAR_CODE && self.fam_in_range() {
            self.set_fam(p, self.cur_fam());
        } else {
            self.set_fam(p, (c / 256) % 16);
        }
        self.set_origin(p, org);
        Ok(())
    }

    // 404
    fn next_math_token(&mut self) -> R {
        loop {
            self.get_x_token()?;
            if self.cur_cmd != SPACER && self.cur_cmd != RELAX {
                return Ok(());
            }
        }
    }

    // 1152
    fn treat_as_active_character(&mut self) -> R {
        self.cur_cs = self.active_control_sequence(self.cur_chr);
        self.cur_cmd = self.eq_type(self.cur_cs);
        self.cur_chr = self.equiv(self.cur_cs);
        self.x_token()?;
        self.back_input()
    }

    /// Store the plane above the eight family bits. A supplementary
    /// character must not alias a TFM slot with the same low byte.
    fn set_unicode_field(&mut self, field: Ptr, code: i32) {
        let mut family = (code >> 24) & 255;
        if (code >> 21) & 7 == 7 && self.fam_in_range() {
            family = self.cur_fam();
        }
        self.set_math_type(field, MATH_CHAR);
        self.set_character(field, code & 0xffff);
        self.set_fam(field, family | ((code >> 8) & 0x1f00));
    }

    pub(crate) fn is_umath_character(&self) -> bool {
        self.unicode
            && match self.cur_cmd {
                DELIM_NUM => self.cur_chr == UNICODE_MATH_FIELDS,
                MATH_CHAR_NUM => self.cur_chr != 0,
                MATH_GIVEN => !(0..=0x7fff).contains(&self.cur_chr),
                _ => false,
            }
    }

    pub(crate) fn umath_character(&mut self) -> R<i32> {
        if self.cur_cmd == MATH_GIVEN {
            Ok(crate::xetexcodes::decode_given(self.cur_chr))
        } else {
            self.scan_umath_value(
                self.cur_cmd == DELIM_NUM || self.cur_chr == crate::xetexcodes::UMATHCHAR,
            )
        }
    }

    pub(crate) fn set_math_letter(&mut self) -> R {
        let code = self.math_code(self.cur_chr);
        if !self.unicode {
            return self.set_math_char(code);
        }
        if code == crate::xetexcodes::ACTIVE_UMATH {
            return self.treat_as_active_character();
        }
        self.append_umath_character(code);
        Ok(())
    }

    pub(crate) fn append_umath_character(&mut self, code: i32) {
        let p = self.new_noad();
        let class = (code >> 21) & 7;
        self.set_type(p, ORD_NOAD + if class == 7 { 0 } else { class });
        self.set_unicode_field(self.nucleus(p), code);
        self.set_origin(self.nucleus(p), self.cur_org);
        self.tail_append(p);
    }

    // 1155
    /// The new noad gets the origin `cur_org`.
    pub fn set_math_char(&mut self, c: i32) -> R {
        if c >= ACTIVE_MATH_CODE {
            return self.treat_as_active_character();
        }
        let p = self.new_noad();
        let nucleus = self.nucleus(p);
        self.set_math_type(nucleus, MATH_CHAR);
        self.set_character(nucleus, c % 256);
        self.set_fam(nucleus, (c / 256) % 16);
        self.set_origin(nucleus, self.cur_org);
        if c >= VAR_CODE {
            if self.fam_in_range() {
                self.set_fam(nucleus, self.cur_fam());
            }
            self.set_type(p, ORD_NOAD);
        } else {
            self.set_type(p, ORD_NOAD + c / 0o10000);
        }
        self.tail_append(p);
        Ok(())
    }

    // 1159
    pub fn math_limit_switch(&mut self) -> R {
        let tail = self.cur_list.tail;
        if self.cur_list.head != tail && self.type_(tail) == OP_NOAD {
            self.set_subtype(tail, self.cur_chr);
            return Ok(());
        }
        self.print_err("Limit controls must follow a math operator");
        self.help(&["I'm ignoring this misplaced \\limits or \\nolimits command."]);
        self.error()
    }

    // 1160
    pub fn scan_delimiter(&mut self, p: Ptr, r: bool) -> R {
        let mut org = self.cur_org;
        if r && self.cur_chr == UNICODE_MATH_FIELDS {
            self.cur_val = self.scan_udel_value()?;
        } else if r {
            self.scan_twenty_seven_bit_int()?;
        } else {
            self.next_math_token()?;
            org = self.cur_org;
            match self.cur_cmd {
                LETTER | OTHER_CHAR => self.cur_val = self.del_code(self.cur_chr),
                DELIM_NUM if self.cur_chr == UNICODE_MATH_FIELDS => {
                    let code = self.scan_umath_value(true)?;
                    self.cur_val =
                        EXTENDED_DELIMITER | ((code >> 3) & 0x1fe00000) | (code & 0x1fffff);
                }
                DELIM_NUM => self.scan_twenty_seven_bit_int()?,
                _ => self.cur_val = -1,
            }
        }
        if self.cur_val < 0 {
            // 1161
            self.print_err("Missing delimiter (. inserted)");
            self.help(&[
                "I was expecting to see something like `(' or `\\{' or",
                "`\\}' here. If you typed, e.g., `{' instead of `\\{', you",
                "should probably delete the `{' by typing `1' now, so that",
                "braces don't get unbalanced. Otherwise just proceed.",
                "Acceptable delimiters are characters whose \\delcode is",
                "nonnegative, or you can use `\\delimiter <delimiter code>'.",
            ]);
            self.back_error()?;
            self.cur_val = 0;
        }
        if self.unicode && self.cur_val >= EXTENDED_DELIMITER {
            let family = (self.cur_val >> 21) & 255;
            self.set_small_fam(p, family | ((self.cur_val >> 8) & 0x1f00));
            self.set_small_char(p, self.cur_val & 0xffff);
            self.set_large_fam(p, 0);
            self.set_large_char(p, 0);
            self.set_origin(p, org);
            return Ok(());
        }
        self.set_small_fam(p, (self.cur_val / 0o4000000) % 16);
        self.set_small_char(p, (self.cur_val / 0o10000) % 256);
        self.set_large_fam(p, (self.cur_val / 256) % 16);
        self.set_large_char(p, self.cur_val % 256);
        self.set_origin(p, org);
        Ok(())
    }

    // 1163
    pub fn math_radical(&mut self) -> R {
        let p = self.new_five_word_noad(RADICAL_NOAD, RADICAL_NOAD_SIZE);
        self.scan_delimiter(self.left_delimiter(p), true)?;
        self.scan_math(self.nucleus(p))
    }

    /// Appends a noad with one extra word after the usual fields.
    fn new_five_word_noad(&mut self, kind: i32, size: i32) -> Ptr {
        let p = self.get_node(size);
        self.tail_append(p);
        self.set_type(p, kind);
        self.set_subtype(p, NORMAL);
        self.clear_field(self.nucleus(p));
        self.clear_field(self.subscr(p));
        self.clear_field(self.supscr(p));
        p
    }

    // 1165
    pub fn math_ac(&mut self) -> R {
        let org = self.cur_org;
        if self.cur_cmd == ACCENT {
            // 1166
            self.print_err("Please use ");
            self.print_esc("mathaccent");
            self.print_s(" for accents in math mode");
            self.help(&[
                "I'm changing \\accent to \\mathaccent here; wish me luck.",
                "(Accents are not the same in formulas as they are in text.)",
            ]);
            self.error()?;
        }
        let p = self.new_five_word_noad(ACCENT_NOAD, ACCENT_NOAD_SIZE);
        let accent = self.accent_chr(p);
        if self.cur_cmd == MATH_ACCENT && self.cur_chr == UNICODE_MATH_FIELDS {
            #[cfg(feature = "opentype")]
            if self.scan_keyword("bottom")? {
                self.set_subtype(p, BOTTOM_ACCENT);
            }
            if self.scan_keyword("fixed")? {
                self.set_subtype(p, self.subtype(p) | FIXED_ACCENT);
            }
            let code = self.scan_umath_value(true)?;
            self.set_unicode_field(accent, code);
            self.set_origin(accent, org);
            return self.scan_math(self.nucleus(p));
        }
        self.set_math_type(accent, MATH_CHAR);
        self.scan_fifteen_bit_int()?;
        self.set_character(accent, self.cur_val % 256);
        if self.cur_val >= VAR_CODE && self.fam_in_range() {
            self.set_fam(accent, self.cur_fam());
        } else {
            self.set_fam(accent, (self.cur_val / 256) % 16);
        }
        self.set_origin(accent, org);
        self.scan_math(self.nucleus(p))
    }

    // 1172
    pub fn append_choices(&mut self) -> R {
        let p = self.new_choice();
        self.tail_append(p);
        self.save_ptr += 1;
        self.set_saved(-1, 0);
        self.push_math(MATH_CHOICE_GROUP)?;
        self.scan_left_brace()
    }

    // 1184
    pub fn fin_mlist(&mut self, p: Ptr) -> R<Ptr> {
        let q;
        let noad = self.cur_list.incompleat_noad;
        if noad != NULL {
            // 1185
            self.set_math_type(self.denominator(noad), SUB_MLIST);
            self.set_info(self.denominator(noad), self.link(self.cur_list.head));
            if p == NULL {
                q = noad;
            } else {
                q = self.info(self.numerator(noad));
                let delimiter = self.cur_list.delim_ptr;
                if self.type_(q) != LEFT_NOAD || delimiter == NULL {
                    return self.confusion("right");
                }
                // Only what follows the last delimiter belongs to the numerator.
                self.set_info(self.numerator(noad), self.link(delimiter));
                self.set_link(delimiter, noad);
                self.set_link(noad, p);
            }
        } else {
            self.set_link(self.cur_list.tail, p);
            q = self.link(self.cur_list.head);
        }
        self.pop_nest();
        Ok(q)
    }

    // 1174
    pub fn build_choices(&mut self) -> R {
        self.unsave()?;
        let p = self.fin_mlist(NULL)?;
        let tail = self.cur_list.tail;
        match self.saved(-1) {
            0 => self.set_display_mlist(tail, p),
            1 => self.set_text_mlist(tail, p),
            2 => self.set_script_mlist(tail, p),
            _ => {
                self.set_script_script_mlist(tail, p);
                self.save_ptr -= 1;
                return Ok(());
            }
        }
        self.set_saved(-1, self.saved(-1) + 1);
        self.push_math(MATH_CHOICE_GROUP)?;
        self.scan_left_brace()
    }

    // 1176
    pub fn sub_sup(&mut self) -> R {
        let mut t = EMPTY;
        let mut p = NULL;
        let tail = self.cur_list.tail;
        if tail != self.cur_list.head && self.scripts_allowed(tail) {
            p = self.supscr(tail) + self.cur_cmd - SUP_MARK;
            t = self.math_type(p);
        }
        if p == NULL || t != EMPTY {
            // 1177
            let noad = self.new_noad();
            self.tail_append(noad);
            p = self.supscr(noad) + self.cur_cmd - SUP_MARK;
            if t != EMPTY {
                if self.cur_cmd == SUP_MARK {
                    self.print_err("Double superscript");
                    self.help(&["I treat `x^1^2' essentially like `x^1{}^2'."]);
                } else {
                    self.print_err("Double subscript");
                    self.help(&["I treat `x_1_2' essentially like `x_1{}_2'."]);
                }
                self.error()?;
            }
        }
        self.scan_math(p)
    }

    // 1181
    pub fn math_fraction(&mut self) -> R {
        let c = self.cur_chr;
        if self.cur_list.incompleat_noad != NULL {
            // 1183
            if c >= DELIMITED_CODE {
                self.scan_delimiter(GARBAGE, false)?;
                self.scan_delimiter(GARBAGE, false)?;
            }
            if c % DELIMITED_CODE == ABOVE_CODE {
                self.scan_normal_dimen()?;
            }
            self.print_err("Ambiguous; you need another { and }");
            self.help(&[
                "I'm ignoring this fraction specification, since I don't",
                "know whether a construction like `x \\over y \\over z'",
                "means `{x \\over y} \\over z' or `x \\over {y \\over z}'.",
            ]);
            return self.error();
        }
        let noad = self.get_node(FRACTION_NOAD_SIZE);
        let head = self.cur_list.head;
        self.cur_list.incompleat_noad = noad;
        self.set_type(noad, FRACTION_NOAD);
        self.set_subtype(noad, NORMAL);
        self.clear_field(self.numerator(noad));
        self.set_math_type(self.numerator(noad), SUB_MLIST);
        self.set_info(self.numerator(noad), self.link(head));
        self.clear_field(self.denominator(noad));
        self.clear_field(self.left_delimiter(noad));
        self.clear_field(self.right_delimiter(noad));
        self.set_link(head, NULL);
        self.cur_list.tail = head;
        // 1182
        if c >= DELIMITED_CODE {
            self.scan_delimiter(self.left_delimiter(noad), false)?;
            self.scan_delimiter(self.right_delimiter(noad), false)?;
        }
        match c % DELIMITED_CODE {
            ABOVE_CODE => {
                self.scan_normal_dimen()?;
                self.set_thickness(noad, self.cur_val);
            }
            OVER_CODE => self.set_thickness(noad, DEFAULT_CODE),
            _ => self.set_thickness(noad, 0),
        }
        Ok(())
    }

    // 1191
    pub fn math_left_right(&mut self) -> R {
        let t = self.cur_chr;
        if t != LEFT_NOAD && self.cur_group != MATH_LEFT_GROUP {
            // 1192
            if self.cur_group == MATH_SHIFT_GROUP {
                self.scan_delimiter(GARBAGE, false)?;
                self.print_err("Extra ");
                if t == MIDDLE_NOAD {
                    self.print_esc("middle");
                    self.help(&["I'm ignoring a \\middle that had no matching \\left."]);
                } else {
                    self.print_esc("right");
                    self.help(&["I'm ignoring a \\right that had no matching \\left."]);
                }
                self.error()?;
            } else {
                self.off_save()?;
            }
            return Ok(());
        }
        let p = self.new_noad();
        if t == MIDDLE_NOAD {
            self.set_type(p, RIGHT_NOAD);
            self.set_subtype(p, MIDDLE_NOAD);
        } else {
            self.set_type(p, t);
        }
        // `delimiter(p)` is the same word as `nucleus(p)`.
        self.scan_delimiter(self.nucleus(p), false)?;
        if t == LEFT_NOAD {
            return self.start_math_segment(p, p);
        }
        let list = self.fin_mlist(p)?;
        self.unsave()?;
        if t == MIDDLE_NOAD {
            return self.start_math_segment(list, p);
        }
        let noad = self.new_noad();
        self.tail_append(noad);
        self.set_type(noad, INNER_NOAD);
        self.set_math_type(self.nucleus(noad), SUB_MLIST);
        self.set_info(self.nucleus(noad), list);
        Ok(())
    }

    /// Starts the group after `\left` or `\middle`. Its list begins with `list`,
    /// everything since `\left`, whose last node is the new delimiter.
    fn start_math_segment(&mut self, list: Ptr, delimiter: Ptr) -> R {
        self.push_math(MATH_LEFT_GROUP)?;
        self.set_link(self.cur_list.head, list);
        self.cur_list.tail = delimiter;
        self.cur_list.delim_ptr = delimiter;
        Ok(())
    }

    // 1194
    pub fn after_math(&mut self) -> R {
        let mut danger = self.math_fonts_missing()?;
        let mut m = self.cur_list.mode;
        let mut l = false;
        let mut p = self.fin_mlist(NULL)?;
        let mut a = NULL;
        if self.cur_list.mode == -m {
            self.check_second_math_shift()?;
            self.cur_mlist = p;
            self.cur_style = TEXT_STYLE;
            self.mlist_penalties = false;
            self.mlist_to_hlist()?;
            a = self.hpack_natural(self.link(TEMP_HEAD))?;
            self.unsave()?;
            self.save_ptr -= 1;
            if self.saved(0) == 1 {
                l = true;
            }
            danger = self.math_fonts_missing()?;
            m = self.cur_list.mode;
            p = self.fin_mlist(NULL)?;
        }
        if m < 0 {
            // 1196
            let before = self.new_math(self.math_surround(), BEFORE);
            self.tail_append(before);
            self.cur_mlist = p;
            self.cur_style = TEXT_STYLE;
            self.mlist_penalties = self.cur_list.mode > 0;
            self.mlist_to_hlist()?;
            self.set_link(self.cur_list.tail, self.link(TEMP_HEAD));
            while self.link(self.cur_list.tail) != NULL {
                self.cur_list.tail = self.link(self.cur_list.tail);
            }
            let after = self.new_math(self.math_surround(), AFTER);
            self.tail_append(after);
            self.cur_list.space_factor = 1000;
            self.unsave()
        } else {
            if a == NULL {
                self.check_second_math_shift()?;
            }
            self.finish_displayed_math(p, a, l, danger)
        }
    }

    // 1195
    /// Reports missing symbol or extension fonts; then the formula is deleted and
    /// the result is true (`danger`).
    fn math_fonts_missing(&mut self) -> R<bool> {
        if self.family_lacks_params(2, TOTAL_MATHSY_PARAMS) {
            self.print_err("Math formula deleted: Insufficient symbol fonts");
            self.help(&[
                "Sorry, but I can't typeset math unless \\textfont 2",
                "and \\scriptfont 2 and \\scriptscriptfont 2 have all",
                "the \\fontdimen values needed in math symbol fonts.",
            ]);
        } else if self.family_lacks_params(3, TOTAL_MATHEX_PARAMS) {
            self.print_err("Math formula deleted: Insufficient extension fonts");
            self.help(&[
                "Sorry, but I can't typeset math unless \\textfont 3",
                "and \\scriptfont 3 and \\scriptscriptfont 3 have all",
                "the \\fontdimen values needed in math extension fonts.",
            ]);
        } else {
            return Ok(false);
        }
        self.error()?;
        self.flush_math()?;
        Ok(true)
    }

    fn family_lacks_params(&self, fam: i32, needed: i32) -> bool {
        [TEXT_SIZE, SCRIPT_SIZE, SCRIPT_SCRIPT_SIZE]
            .iter()
            .any(|size| self.fnt(self.fam_fnt(fam + size)).params < needed)
    }

    // 1197
    pub(crate) fn check_second_math_shift(&mut self) -> R {
        self.get_x_token()?;
        if self.cur_cmd != MATH_SHIFT {
            self.print_err("Display math should end with $$");
            self.help(&[
                "The `$' that I just saw supposedly matches a previous `$$'.",
                "So I shall assume that you typed `$$' both times.",
            ]);
            self.back_error()?;
        }
        Ok(())
    }

    // 1199
    /// `p` is the mlist of the display, `a` the box with the equation number or
    /// null, `l` is true when the number goes to the left.
    fn finish_displayed_math(&mut self, mut p: Ptr, a: Ptr, l: bool, danger: bool) -> R {
        self.cur_mlist = p;
        self.cur_style = DISPLAY_STYLE;
        self.mlist_penalties = false;
        self.mlist_to_hlist()?;
        p = self.link(TEMP_HEAD);
        self.adjust_tail = ADJUST_HEAD;
        let mut b = self.hpack_natural(p)?;
        p = self.list_ptr(b);
        let t = self.adjust_tail;
        self.adjust_tail = NULL;
        let mut w = self.width(b);
        let z = self.display_width();
        let s = self.display_indent();
        let (mut e, mut q) = (0, 0);
        if a != NULL && !danger {
            e = self.width(a);
            q = e + self.math_quad(TEXT_SIZE);
        }
        if w + q > z {
            // 1201
            if e != 0
                && (w - self.total_shrink[NORMAL as usize] + q <= z
                    || self.total_shrink[FIL as usize] != 0
                    || self.total_shrink[FILL as usize] != 0
                    || self.total_shrink[FILLL as usize] != 0)
            {
                self.free_node(b, BOX_NODE_SIZE);
                b = self.hpack(p, z - q, EXACTLY)?;
            } else {
                e = 0;
                if w > z {
                    self.free_node(b, BOX_NODE_SIZE);
                    b = self.hpack(p, z, EXACTLY)?;
                }
            }
            w = self.width(b);
        }
        self.set_subtype(b, DISPLAY_BOX);
        if a != NULL {
            self.set_subtype(a, DISPLAY_BOX);
        }
        // 1202
        let mut d = self.half(z - w);
        if e > 0 && d < 2 * e {
            d = self.half(z - w - e);
            if p != NULL && !self.is_char_node(p) && self.type_(p) == GLUE_NODE {
                d = 0;
            }
        }
        // 1203
        let penalty = self.new_penalty(self.pre_display_penalty());
        self.tail_append(penalty);
        let (g1, mut g2);
        // In right-to-left text everything is seen from the right.
        let direction = if self.config.extended {
            self.pre_display_direction()
        } else {
            0
        };
        let edge = if direction < 0 { -(s + z) } else { s };
        if d + edge <= self.pre_display_size() || l {
            g1 = ABOVE_DISPLAY_SKIP_CODE;
            g2 = BELOW_DISPLAY_SKIP_CODE;
        } else {
            g1 = ABOVE_DISPLAY_SHORT_SKIP_CODE;
            g2 = BELOW_DISPLAY_SHORT_SKIP_CODE;
        }
        if l && e == 0 {
            self.append_display_line(a, 0, direction)?;
            let penalty = self.new_penalty(INF_PENALTY);
            self.tail_append(penalty);
        } else {
            let glue = self.new_param_glue(g1);
            self.tail_append(glue);
        }
        // 1204
        if e != 0 {
            let r = self.new_kern(z - w - e - d);
            if l != (direction < 0) {
                self.set_link(a, r);
                self.set_link(r, b);
                b = a;
            } else {
                self.set_link(b, r);
                self.set_link(r, a);
            }
            if l {
                d = 0;
            }
            if direction == 0 {
                b = self.hpack_natural(b)?;
            }
        }
        self.append_display_line(b, d, direction)?;
        // 1205
        if a != NULL && e == 0 && !l {
            let penalty = self.new_penalty(INF_PENALTY);
            self.tail_append(penalty);
            self.append_display_line(a, z - self.width(a), direction)?;
            g2 = 0;
        }
        if t != ADJUST_HEAD {
            self.set_link(self.cur_list.tail, self.link(ADJUST_HEAD));
            self.cur_list.tail = t;
        }
        let penalty = self.new_penalty(self.post_display_penalty());
        self.tail_append(penalty);
        if g2 > 0 {
            let glue = self.new_param_glue(g2);
            self.tail_append(glue);
        }
        self.resume_after_display()
    }

    /// Appends a line of a display: the list `b`, which starts at distance `d` from
    /// the side where text with the given direction starts.
    fn append_display_line(&mut self, b: Ptr, d: Scaled, direction: i32) -> R {
        if direction == 0 {
            self.set_shift_amount(b, self.display_indent() + d);
            self.append_to_vlist(b);
            return Ok(());
        }
        let d = if direction < 0 {
            self.display_width() - self.list_width(b) - d
        } else {
            d
        };
        let line = self.frame_display(b, d)?;
        self.append_to_vlist(line);
        Ok(())
    }

    /// Width of a list that consists of boxes and kerns.
    pub(crate) fn list_width(&self, mut p: Ptr) -> Scaled {
        let mut width: Scaled = 0;
        while p != NULL {
            width = width.wrapping_add(self.width(p));
            p = self.link(p);
        }
        width
    }

    // 1200
    pub fn resume_after_display(&mut self) -> R {
        if self.cur_group != MATH_SHIFT_GROUP {
            return self.confusion("display");
        }
        self.unsave()?;
        self.cur_list.prev_graf += 3;
        self.drop_line_frame();
        let segments = std::mem::replace(&mut self.cur_list.open_segments, NULL);
        self.push_nest()?;
        self.cur_list.open_segments = segments;
        self.cur_list.mode = HMODE;
        self.cur_list.space_factor = 1000;
        // `set_cur_lang` (934)
        let language = self.language();
        self.cur_lang = if language <= 0 || language > 255 {
            0
        } else {
            language
        };
        self.cur_list.clang = self.cur_lang;
        self.cur_list.prev_graf = (self.norm_min(self.left_hyphen_min()) * 0o100
            + self.norm_min(self.right_hyphen_min()))
            * 0o200000
            + self.cur_lang;
        // 443
        self.get_x_token()?;
        if self.cur_cmd != SPACER {
            self.back_input()?;
        }
        if self.nest.len() == 1 {
            self.build_page()?;
        }
        Ok(())
    }
}
