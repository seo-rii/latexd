//! Basic scanning subroutines (part 26): keywords, integers, dimensions, glue,
//! rule sizes and the internal quantities behind `\the`.

use crate::constants::*;
use crate::expand::EXPAND_DEPTH;
use crate::extcodes::*;
use crate::hash::CsCharacter;
use crate::state::*;

const PLUS_TOKEN: i32 = OTHER_TOKEN + b'+' as i32;
const MINUS_TOKEN: i32 = OTHER_TOKEN + b'-' as i32;

impl Engine {
    // 403
    pub fn scan_left_brace(&mut self) -> R {
        // 404
        loop {
            self.get_x_token()?;
            if self.cur_cmd != SPACER && self.cur_cmd != RELAX {
                break;
            }
        }
        if self.cur_cmd != LEFT_BRACE {
            self.print_err("Missing { inserted");
            self.help(&[
                "A left brace was mandatory here, so I've put one in.",
                "You might want to delete and/or insert some corrections",
                "so that I will find a matching right brace soon.",
                "(If you're confused by all this, try typing `I}' now.)",
            ]);
            self.back_error()?;
            self.cur_tok = LEFT_BRACE_TOKEN + i32::from(b'{');
            self.cur_cmd = LEFT_BRACE;
            self.cur_chr = i32::from(b'{');
            self.align_state += 1;
        }
        Ok(())
    }

    // 405
    pub fn scan_optional_equals(&mut self) -> R {
        self.next_non_blank()?;
        if self.cur_tok != OTHER_TOKEN + i32::from(b'=') {
            self.back_input()?;
        }
        Ok(())
    }

    // 406
    /// Gets the next token that is neither a space nor expandable.
    pub fn next_non_blank(&mut self) -> R {
        loop {
            self.get_x_token()?;
            if self.cur_cmd != SPACER {
                return Ok(());
            }
        }
    }

    // 407
    pub fn scan_keyword(&mut self, s: &str) -> R<bool> {
        let s = s.as_bytes();
        let mut p = BACKUP_HEAD;
        self.set_link(p, NULL);
        let mut k = 0;
        while k < s.len() {
            self.get_x_token()?;
            let c = i32::from(s[k]);
            if self.cur_cs == 0
                && (self.cur_chr == c || self.cur_chr == c - i32::from(b'a') + i32::from(b'A'))
            {
                // 371: store_new_token
                let q = self.get_avail();
                self.set_link(p, q);
                self.set_info(q, self.cur_tok);
                self.set_origin(q, self.cur_org);
                p = q;
                k += 1;
            } else if self.cur_cmd != SPACER || p != BACKUP_HEAD {
                self.back_input()?;
                if p != BACKUP_HEAD {
                    self.back_list(self.link(BACKUP_HEAD))?;
                }
                return Ok(false);
            }
        }
        self.flush_list(self.link(BACKUP_HEAD));
        Ok(true)
    }

    // 408
    pub fn mu_error(&mut self) -> R {
        self.print_err("Incompatible glue units");
        self.help(&["I'm going to assume that 1mu=1pt when they're mixed."]);
        self.error()
    }

    /// 413
    ///
    /// A quantity can need another one, as in `\count\count1`. The depth is
    /// limited because an endless macro would exhaust the native stack.
    pub fn scan_something_internal(&mut self, level: i32, negative: bool) -> R {
        self.quantity_depth += 1;
        if self.quantity_depth >= EXPAND_DEPTH {
            return self.overflow("expansion depth", EXPAND_DEPTH);
        }
        self.scan_quantity(level, negative)?;
        self.quantity_depth -= 1;
        Ok(())
    }

    fn scan_quantity(&mut self, level: i32, negative: bool) -> R {
        let mut m = self.cur_chr;
        match self.cur_cmd {
            LAST_ITEM if (PDFTEX_VERSION_CODE..=PDF_LAST_LINK_CODE).contains(&m) => {
                let value = self.pdf_quantity(m);
                self.scanned_result(value, INT_VAL);
            }
            DEF_CODE => {
                // 414
                self.scan_char_num()?;
                use crate::xetexcodes::{
                    EXTENDED_DELIMITER, UDELCODE, UDELCODENUM, UMATHCODE, UMATHCODENUM,
                    classic_math,
                };
                let code = match m {
                    UDELCODE => {
                        self.print_err("Can't use \\Udelcode as a number (try \\Udelcodenum)");
                        self.help(&[
                            "\\Udelcode is for setting a delcode from separate values;",
                            "use \\Udelcodenum to access them as single values.",
                        ]);
                        self.error()?;
                        0
                    }
                    UDELCODENUM => self.del_code(self.cur_val),
                    DEL_CODE_BASE if self.unicode => {
                        let value = self.del_code(self.cur_val);
                        if value >= EXTENDED_DELIMITER {
                            self.print_err("Extended delcode used as delcode");
                            self.help(&[
                                "A delimiter code must be between 0 and \"7FFFFFF.",
                                "I changed this one to zero.",
                            ]);
                            self.error()?;
                            0
                        } else {
                            value
                        }
                    }
                    UMATHCODE => {
                        self.print_err("Can't use \\Umathcode as a number (try \\Umathcodenum)");
                        self.help(&[
                            "\\Umathcode is for setting a mathcode from separate values;",
                            "use \\Umathcodenum to access them as single values.",
                        ]);
                        self.error()?;
                        0
                    }
                    UMATHCODENUM => self.math_code(self.cur_val),
                    MATH_CODE_BASE if self.unicode => {
                        let code = self.math_code(self.cur_val);
                        if let Some(short) = classic_math(code) {
                            short
                        } else {
                            self.print_err("Extended mathchar used as mathchar");
                            self.help(&[
                                "A mathchar number must be between 0 and \"7FFF.",
                                "I changed this one to zero.",
                            ]);
                            self.int_error(code)?;
                            0
                        }
                    }
                    _ => self.code(m, self.cur_val),
                };
                self.scanned_result(code, INT_VAL);
            }
            TOKS_REGISTER | ASSIGN_TOKS | DEF_FAMILY | SET_FONT | DEF_FONT => {
                // 415
                if level != TOK_VAL {
                    self.print_err("Missing number, treated as zero");
                    self.help(&[
                        "A number should have been here; I inserted `0'.",
                        "(If you can't figure out why I needed to see a number,",
                        "look up `weird error' in the index to The TeXbook.)",
                    ]);
                    self.back_error()?;
                    self.scanned_result(0, DIMEN_VAL);
                } else if self.cur_cmd <= ASSIGN_TOKS {
                    if self.cur_cmd < ASSIGN_TOKS {
                        m = self.scan_toks_register(m)?;
                    }
                    self.scanned_result(self.entry(m).equiv, TOK_VAL);
                } else {
                    self.back_input()?;
                    self.scan_font_ident()?;
                    self.scanned_result(FONT_ID_BASE + self.cur_val, IDENT_VAL);
                }
            }
            IGNORE_SPACES if m == PRIMITIVE_MARK_CODE => {
                self.get_marked_primitive()?;
                return self.scan_quantity(level, negative);
            }
            ASSIGN_INT => self.scanned_result(self.register_value(m), INT_VAL),
            ASSIGN_DIMEN => self.scanned_result(self.equiv(m), DIMEN_VAL),
            ASSIGN_GLUE => self.scanned_result(self.equiv(m), GLUE_VAL),
            ASSIGN_MU_GLUE => self.scanned_result(self.equiv(m), MU_VAL),
            SET_AUX => {
                // 418
                if self.cur_list.mode.abs() != m {
                    self.print_err("Improper ");
                    self.print_cmd_chr(SET_AUX, m);
                    self.help(&[
                        "You can refer to \\spacefactor only in horizontal mode;",
                        "you can refer to \\prevdepth only in vertical mode; and",
                        "neither of these is meaningful inside \\write. So",
                        "I'm forgetting what you said and using zero instead.",
                    ]);
                    self.error()?;
                    self.scanned_zero(level);
                } else if m == VMODE {
                    self.scanned_result(self.cur_list.prev_depth, DIMEN_VAL);
                } else {
                    self.scanned_result(self.cur_list.space_factor, INT_VAL);
                }
            }
            SET_PREV_GRAF => {
                // 422
                let lines = if self.cur_list.mode == 0 {
                    0
                } else if self.cur_list.mode.abs() == VMODE {
                    self.cur_list.prev_graf
                } else {
                    self.nest
                        .iter()
                        .rev()
                        .find(|list| list.mode.abs() == VMODE)
                        .map_or(0, |list| list.prev_graf)
                };
                self.scanned_result(lines, INT_VAL);
            }
            SET_PAGE_INT => {
                // 419
                let value = match m {
                    0 => self.ship.dead_cycles,
                    INTERACTION_MODE_CODE => self.interaction,
                    _ => self.insert_penalties,
                };
                self.scanned_result(value, INT_VAL);
            }
            SET_PAGE_DIMEN => {
                // 421
                let value = if self.page_contents == EMPTY && !self.output_active {
                    if m == 0 { MAX_DIMEN } else { 0 }
                } else {
                    self.page_so_far[m as usize]
                };
                self.scanned_result(value, DIMEN_VAL);
            }
            SET_SHAPE => {
                // 423
                let p = self.par_shape_ptr();
                let value = if m != PAR_SHAPE_LOC {
                    self.scan_penalty_item(m)?
                } else if p == NULL {
                    0
                } else {
                    self.info(p)
                };
                self.scanned_result(value, INT_VAL);
            }
            SET_BOX_DIMEN => {
                // 420
                self.scan_register_num()?;
                let b = self.box_(self.cur_val);
                let value = if b == NULL { 0 } else { self.mem_sc(b + m) };
                self.scanned_result(value, DIMEN_VAL);
            }
            MATH_GIVEN if self.unicode => {
                self.scanned_result(crate::xetexcodes::decode_given(self.cur_chr), INT_VAL)
            }
            CHAR_GIVEN | MATH_GIVEN => self.scanned_result(self.cur_chr, INT_VAL),
            ASSIGN_FONT_DIMEN => {
                // 425
                self.find_font_dimen(false)?;
                self.font_info.ensure(self.fmem_ptr);
                self.font_info.set(self.fmem_ptr, Word::of_int(0));
                self.scanned_result(self.font_info.get(self.cur_val).int(), DIMEN_VAL);
            }
            ASSIGN_FONT_INT => {
                // 426
                self.scan_font_ident()?;
                let f = self.cur_val;
                let value = match m {
                    0 => self.fnt(f).hyphen_char,
                    1 => self.fnt(f).skew_char,
                    _ => self.scan_font_code(m, f)?,
                };
                self.scanned_result(value, INT_VAL);
            }
            #[cfg(feature = "luatex")]
            REGISTER if m == crate::luatex::attributes::REGISTER_CODE => {
                let place = self.scan_attribute_place()?;
                self.scanned_result(self.register_value(place), INT_VAL);
            }
            REGISTER => {
                // 427
                self.scan_register_num()?;
                let n = self.cur_val;
                let value = match m {
                    INT_VAL => self.count(n),
                    DIMEN_VAL => self.dimen(n),
                    GLUE_VAL => self.skip(n),
                    _ => self.mu_skip(n),
                };
                self.scanned_result(value, m);
            }
            LAST_ITEM if m > BADNESS_CODE => {
                return self.scan_extended_item(m, level, negative);
            }
            LAST_ITEM => self.fetch_last_item(),
            _ => {
                // 428
                self.print_err("You can't use `");
                self.print_cmd_chr(self.cur_cmd, self.cur_chr);
                self.print_s("' after ");
                self.print_esc("the");
                self.help(&["I'm forgetting what you said and using zero instead."]);
                self.error()?;
                self.scanned_zero(level);
            }
        }
        while self.cur_val_level > level {
            // 429
            if self.cur_val_level == GLUE_VAL {
                self.cur_val = self.width(self.cur_val);
            } else if self.cur_val_level == MU_VAL {
                self.mu_error()?;
            }
            self.cur_val_level -= 1;
        }
        // 430
        if negative {
            if self.cur_val_level >= GLUE_VAL {
                self.cur_val = self.new_spec(self.cur_val);
                // 431
                let q = self.cur_val;
                self.set_width(q, self.width(q).wrapping_neg());
                self.set_stretch(q, self.stretch(q).wrapping_neg());
                self.set_shrink(q, self.shrink(q).wrapping_neg());
            } else {
                self.cur_val = self.cur_val.wrapping_neg();
            }
        } else if self.cur_val_level >= GLUE_VAL && self.cur_val_level <= MU_VAL {
            self.add_glue_ref(self.cur_val);
        }
        Ok(())
    }

    // 413
    #[inline]
    fn scanned_result(&mut self, value: i32, level: i32) {
        self.cur_val = value;
        self.cur_val_level = level;
    }

    /// The zero that replaces a quantity after an error (418, 428).
    fn scanned_zero(&mut self, level: i32) {
        self.scanned_result(0, if level != TOK_VAL { DIMEN_VAL } else { INT_VAL });
    }

    // 424
    fn fetch_last_item(&mut self) {
        if self.cur_chr > GLUE_VAL {
            self.cur_val = if self.cur_chr == INPUT_LINE_NO_CODE {
                let line = self.current_line();
                self.use_line_number(line.file);
                line.number
            } else {
                self.last_badness
            };
            self.cur_val_level = INT_VAL;
            return;
        }
        self.cur_val = if self.cur_chr == GLUE_VAL {
            ZERO_GLUE
        } else {
            0
        };
        self.cur_val_level = self.cur_chr;
        let (mode, tail) = (self.cur_list.mode, self.last_item());
        if !self.is_char_node(tail) && mode != 0 {
            match self.cur_chr {
                INT_VAL => {
                    if self.type_(tail) == PENALTY_NODE {
                        self.cur_val = self.penalty(tail);
                    }
                }
                DIMEN_VAL => {
                    if self.type_(tail) == KERN_NODE {
                        self.cur_val = self.width(tail);
                    }
                }
                _ => {
                    if self.type_(tail) == GLUE_NODE {
                        self.cur_val = self.glue_ptr(tail);
                        if self.subtype(tail) == MU_GLUE {
                            self.cur_val_level = MU_VAL;
                        }
                    }
                }
            }
        } else if mode == VMODE && tail == self.cur_list.head {
            match self.cur_chr {
                INT_VAL => self.cur_val = self.last_penalty,
                DIMEN_VAL => self.cur_val = self.last_kern,
                _ => {
                    if self.last_glue != MAX_HALFWORD {
                        self.cur_val = self.last_glue;
                    }
                }
            }
        }
    }

    /// Both assignment and \the scan the same pair of class numbers.
    pub(crate) fn scan_toks_register(&mut self, operand: i32) -> R<Ptr> {
        use crate::charcodes::{IGNORED_CLASS, INTER_CHAR_BASE, transition_place};
        if operand != INTER_CHAR_BASE {
            self.scan_register_num()?;
            return Ok(TOKS_BASE + self.cur_val);
        }
        let mut pair = [0; 2];
        for class in &mut pair {
            self.scan_bounded_int(
                IGNORED_CLASS,
                "Bad character class",
                "A class for inter-character transitions must be between 0 and 4095.",
            )?;
            *class = self.cur_val;
        }
        Ok(transition_place(pair[0], pair[1]))
    }

    /// Scans an integer that must lie between 0 and `max` (433 to 437).
    pub(crate) fn scan_bounded_int(&mut self, max: i32, message: &str, help: &'static str) -> R {
        self.scan_int()?;
        if self.cur_val < 0 || self.cur_val > max {
            self.print_err(message);
            self.help(&[help, "I changed this one to zero."]);
            self.int_error(self.cur_val)?;
            self.cur_val = 0;
        }
        Ok(())
    }

    pub(crate) fn scan_family(&mut self) -> R {
        if self.unicode {
            self.scan_bounded_int(
                255,
                "Bad math family",
                "Since I expected to read a number between 0 and 255,",
            )
        } else {
            self.scan_four_bit_int()
        }
    }

    pub(crate) fn scan_family_place(&mut self, base: Ptr) -> R<Ptr> {
        self.scan_family()?;
        Ok(crate::charcodes::family_place(
            base - MATH_FONT_BASE,
            self.cur_val,
        ))
    }

    // 433
    pub fn scan_eight_bit_int(&mut self) -> R {
        self.scan_bounded_int(
            255,
            "Bad register code",
            "A register number must be between 0 and 255.",
        )
    }

    /// Reads a register number into `cur_val`: at most 255 without the
    /// extensions, else at most 32767.
    pub fn scan_register_num(&mut self) -> R {
        if !self.config.extended {
            return self.scan_eight_bit_int();
        }
        self.scan_bounded_int(
            MAX_REGISTERS - 1,
            "Bad register code",
            "A register number must be between 0 and 32767.",
        )
    }

    // 434
    pub fn scan_char_num(&mut self) -> R {
        if self.unicode {
            return self.scan_bounded_int(
                MAX_CHAR,
                "Bad character code",
                "A Unicode scalar value must be between 0 and \"10FFFF.",
            );
        }
        self.scan_bounded_int(
            255,
            "Bad character code",
            "A character number must be between 0 and 255.",
        )
    }

    // 435
    pub fn scan_four_bit_int(&mut self) -> R {
        self.scan_bounded_int(
            15,
            "Bad number",
            "Since I expected to read a number between 0 and 15,",
        )
    }

    // 436
    pub fn scan_fifteen_bit_int(&mut self) -> R {
        self.scan_bounded_int(
            0o77777,
            "Bad mathchar",
            "A mathchar number must be between 0 and 32767.",
        )
    }

    // 437
    pub fn scan_twenty_seven_bit_int(&mut self) -> R {
        self.scan_bounded_int(
            0o777777777,
            "Bad delimiter code",
            "A numeric delimiter code must be between 0 and 2^{27}-1.",
        )
    }

    // 440
    pub fn scan_int(&mut self) -> R {
        self.radix = 0;
        let negative = self.scan_signs()?;
        if self.cur_cmd == IGNORE_SPACES && self.cur_chr == PRIMITIVE_MARK_CODE {
            self.get_marked_primitive()?;
        }
        if self.cur_tok == ALPHA_TOKEN {
            self.scan_alphabetic_constant()?;
        } else if self.cur_cmd >= MIN_INTERNAL && self.cur_cmd <= MAX_INTERNAL {
            self.scan_something_internal(INT_VAL, false)?;
        } else {
            self.scan_numeric_constant()?;
        }
        if negative {
            self.cur_val = self.cur_val.wrapping_neg();
        }
        Ok(())
    }

    // 441
    /// Gets the next token that is neither a space nor a sign. True if the
    /// number of minus signs was odd.
    pub(crate) fn scan_signs(&mut self) -> R<bool> {
        let mut negative = false;
        loop {
            self.next_non_blank()?;
            if self.cur_tok == MINUS_TOKEN {
                negative = !negative;
                self.cur_tok = PLUS_TOKEN;
            }
            if self.cur_tok != PLUS_TOKEN {
                return Ok(negative);
            }
        }
    }

    // 442
    fn scan_alphabetic_constant(&mut self) -> R {
        self.get_token()?;
        if self.cur_tok < CS_TOKEN_FLAG {
            self.cur_val = self.cur_chr;
            if self.cur_cmd <= RIGHT_BRACE {
                if self.cur_cmd == RIGHT_BRACE {
                    self.align_state += 1;
                } else {
                    self.align_state -= 1;
                }
            }
        } else {
            self.cur_val = match self.character_of(self.cur_tok - CS_TOKEN_FLAG) {
                Some(CsCharacter::Active(c) | CsCharacter::Single(c)) => c,
                None => NO_CHAR,
            };
        }
        if self.cur_val > MAX_CHAR {
            self.print_err("Improper alphabetic constant");
            self.help(&[
                "A one-character control sequence belongs after a ` mark.",
                "So I'm essentially inserting \\0 here.",
            ]);
            self.cur_val = i32::from(b'0');
            self.back_error()
        } else {
            self.scan_optional_space()
        }
    }

    // 443
    /// Skips one space token if it comes next.
    pub fn scan_optional_space(&mut self) -> R {
        self.get_x_token()?;
        if self.cur_cmd != SPACER {
            self.back_input()?;
        }
        Ok(())
    }

    // 444
    fn scan_numeric_constant(&mut self) -> R {
        self.radix = 10;
        let mut m = 214_748_364;
        if self.cur_tok == OCTAL_TOKEN {
            self.radix = 8;
            m = 0o2000000000;
            self.get_x_token()?;
        } else if self.cur_tok == HEX_TOKEN {
            self.radix = 16;
            m = 0o1000000000;
            self.get_x_token()?;
        }
        let mut vacuous = true;
        let mut ok_so_far = true;
        self.cur_val = 0;
        // 445. `radix` is read again for each digit: expansion of the following
        // tokens can scan another number and change it.
        loop {
            let d = if self.cur_tok < ZERO_TOKEN + self.radix
                && self.cur_tok >= ZERO_TOKEN
                && self.cur_tok <= ZERO_TOKEN + 9
            {
                self.cur_tok - ZERO_TOKEN
            } else if self.radix == 16 {
                if self.cur_tok <= A_TOKEN + 5 && self.cur_tok >= A_TOKEN {
                    self.cur_tok - A_TOKEN + 10
                } else if self.cur_tok <= OTHER_A_TOKEN + 5 && self.cur_tok >= OTHER_A_TOKEN {
                    self.cur_tok - OTHER_A_TOKEN + 10
                } else {
                    break;
                }
            } else {
                break;
            };
            vacuous = false;
            if self.cur_val >= m && (self.cur_val > m || d > 7 || self.radix != 10) {
                if ok_so_far {
                    self.print_err("Number too big");
                    self.help(&[
                        "I can only go up to 2147483647='17777777777=\"7FFFFFFF,",
                        "so I'm using that number instead of yours.",
                    ]);
                    self.error()?;
                    self.cur_val = INFINITY;
                    ok_so_far = false;
                }
            } else {
                self.cur_val = self.cur_val.wrapping_mul(self.radix).wrapping_add(d);
            }
            self.get_x_token()?;
        }
        if vacuous {
            // 446
            self.print_err("Missing number, treated as zero");
            self.help(&[
                "A number should have been here; I inserted `0'.",
                "(If you can't figure out why I needed to see a number,",
                "look up `weird error' in the index to The TeXbook.)",
            ]);
            self.back_error()?;
        } else if self.cur_cmd != SPACER {
            self.back_input()?;
        }
        Ok(())
    }

    // 448
    pub fn scan_dimen(&mut self, mu: bool, inf: bool, shortcut: bool) -> R {
        let mut f = 0;
        self.arith_error = false;
        self.cur_order = NORMAL;
        let mut negative = false;
        // Leaving this block early is `goto attach_sign`.
        'attach_sign: {
            if !shortcut {
                negative = self.scan_signs()?;
                if self.cur_cmd >= MIN_INTERNAL && self.cur_cmd <= MAX_INTERNAL {
                    // 449
                    if mu {
                        self.scan_something_internal(MU_VAL, false)?;
                        self.coerce_glue();
                        if self.cur_val_level == MU_VAL {
                            break 'attach_sign;
                        }
                        if self.cur_val_level != INT_VAL {
                            self.mu_error()?;
                        }
                    } else {
                        self.scan_something_internal(DIMEN_VAL, false)?;
                        if self.cur_val_level == DIMEN_VAL {
                            break 'attach_sign;
                        }
                    }
                } else {
                    self.back_input()?;
                    if self.cur_tok == CONTINENTAL_POINT_TOKEN {
                        self.cur_tok = POINT_TOKEN;
                    }
                    if self.cur_tok != POINT_TOKEN {
                        self.scan_int()?;
                    } else {
                        self.radix = 10;
                        self.cur_val = 0;
                    }
                    if self.cur_tok == CONTINENTAL_POINT_TOKEN {
                        self.cur_tok = POINT_TOKEN;
                    }
                    if self.radix == 10 && self.cur_tok == POINT_TOKEN {
                        f = self.scan_decimal_fraction()?;
                    }
                }
            }
            if self.cur_val < 0 {
                negative = !negative;
                self.cur_val = self.cur_val.wrapping_neg();
            }
            if self.scan_units(mu, inf, f)? {
                break 'attach_sign;
            }
            self.scan_optional_space()?;
        }
        if self.arith_error || self.cur_val.wrapping_abs() >= 0o10000000000 {
            // 460
            self.print_err("Dimension too large");
            self.help(&[
                "I can't work with sizes bigger than about 19 feet.",
                "Continue and I'll use the largest value I can.",
            ]);
            self.error()?;
            self.cur_val = MAX_DIMEN;
            self.arith_error = false;
        }
        if negative {
            self.cur_val = self.cur_val.wrapping_neg();
        }
        Ok(())
    }

    // 448
    pub fn scan_normal_dimen(&mut self) -> R {
        self.scan_dimen(false, false, false)
    }

    // 451
    fn coerce_glue(&mut self) {
        if self.cur_val_level >= GLUE_VAL {
            let v = self.width(self.cur_val);
            self.delete_glue_ref(self.cur_val);
            self.cur_val = v;
        }
    }

    // 452
    /// Scans the digits after a decimal point. The digits wait in a local array,
    /// because `dig` can change while the next token is expanded.
    pub(crate) fn scan_decimal_fraction(&mut self) -> R<i32> {
        let mut digits = [0; 17];
        let mut k = 0;
        self.get_token()?;
        loop {
            self.get_x_token()?;
            if self.cur_tok > ZERO_TOKEN + 9 || self.cur_tok < ZERO_TOKEN {
                break;
            }
            if k < 17 {
                digits[k] = self.cur_tok - ZERO_TOKEN;
                k += 1;
            }
        }
        self.dig[..k].copy_from_slice(&digits[..k]);
        let f = self.round_decimals(k as i32);
        if self.cur_cmd != SPACER {
            self.back_input()?;
        }
        Ok(f)
    }

    // 453
    /// Scans a unit and multiplies `cur_val + f / 2^16` by it. True if the unit
    /// was an internal dimension (`goto attach_sign`).
    fn scan_units(&mut self, mu: bool, inf: bool, mut f: i32) -> R<bool> {
        if inf && self.scan_keyword("fil")? {
            // 454
            self.cur_order = FIL;
            while self.scan_keyword("l")? {
                if self.cur_order == FILLL {
                    self.print_err("Illegal unit of measure (");
                    self.print_s("replaced by filll)");
                    self.help(&["I dddon't go any higher than filll."]);
                    self.error()?;
                } else {
                    self.cur_order += 1;
                }
            }
            self.attach_fraction(f);
            return Ok(false);
        }
        // 455
        let save_cur_val = self.cur_val;
        self.next_non_blank()?;
        let internal_unit = if self.cur_cmd < MIN_INTERNAL || self.cur_cmd > MAX_INTERNAL {
            self.back_input()?;
            if mu {
                None
            } else if self.scan_keyword("em")? {
                // 558
                let v = self.quad(self.cur_font());
                self.scan_optional_space()?;
                Some(v)
            } else if self.scan_keyword("ex")? {
                // 559
                let v = self.x_height(self.cur_font());
                self.scan_optional_space()?;
                Some(v)
            } else if self.config.extended && self.scan_keyword("px")? {
                self.scan_optional_space()?;
                Some(self.pdf_px_dimen())
            } else {
                None
            }
        } else {
            if mu {
                self.scan_something_internal(MU_VAL, false)?;
                self.coerce_glue();
                if self.cur_val_level != MU_VAL {
                    self.mu_error()?;
                }
            } else {
                self.scan_something_internal(DIMEN_VAL, false)?;
            }
            Some(self.cur_val)
        };
        if let Some(v) = internal_unit {
            let y = self.xn_over_d(v, f, UNITY);
            self.cur_val = self.mult_and_add(save_cur_val, v, y, MAX_DIMEN);
            return Ok(true);
        }
        if mu {
            // 456
            if !self.scan_keyword("mu")? {
                self.print_err("Illegal unit of measure (");
                self.print_s("mu inserted)");
                self.help(&[
                    "The unit of measurement in math glue must be mu.",
                    "To recover gracefully from this error, it's best to",
                    "delete the erroneous units; e.g., type `2' to delete",
                    "two letters. (See Chapter 27 of The TeXbook.)",
                ]);
                self.error()?;
            }
            self.attach_fraction(f);
            return Ok(false);
        }
        if self.scan_keyword("true")? {
            // 457
            self.prepare_mag()?;
            let mag = self.mag();
            if mag != 1000 {
                self.cur_val = self.xn_over_d(self.cur_val, 1000, mag);
                // The sum can pass 2^31 when `mag` is close to its maximum 32768.
                f = (1000 * f).wrapping_add(UNITY.wrapping_mul(self.remainder)) / mag;
                self.cur_val += f / UNITY;
                f %= UNITY;
            }
        }
        if self.scan_keyword("pt")? {
            self.attach_fraction(f);
            return Ok(false);
        }
        // 458
        let (num, denom) = if self.scan_keyword("in")? {
            (7227, 100)
        } else if self.scan_keyword("pc")? {
            (12, 1)
        } else if self.scan_keyword("cm")? {
            (7227, 254)
        } else if self.scan_keyword("mm")? {
            (7227, 2540)
        } else if self.scan_keyword("bp")? {
            (7227, 7200)
        } else if self.scan_keyword("dd")? {
            (1238, 1157)
        } else if self.scan_keyword("cc")? {
            (14856, 1157)
        } else if self.scan_keyword("sp")? {
            return Ok(false);
        } else if self.config.extended && self.scan_keyword("nd")? {
            (685, 642)
        } else if self.config.extended && self.scan_keyword("nc")? {
            (1370, 107)
        } else {
            // 459
            self.print_err("Illegal unit of measure (");
            self.print_s("pt inserted)");
            self.help(&[
                "Dimensions can be in units of em, ex, in, pt, pc,",
                if self.config.extended {
                    "cm, mm, dd, cc, nd, nc, bp, or sp; but yours is a new one!"
                } else {
                    "cm, mm, dd, cc, bp, or sp; but yours is a new one!"
                },
                "I'll assume that you meant to say pt, for printer's points.",
                "To recover gracefully from this error, it's best to",
                "delete the erroneous units; e.g., type `2' to delete",
                "two letters. (See Chapter 27 of The TeXbook.)",
            ]);
            self.error()?;
            self.attach_fraction(f);
            return Ok(false);
        };
        self.cur_val = self.xn_over_d(self.cur_val, num, denom);
        f = (num * f + UNITY * self.remainder) / denom;
        self.cur_val += f / UNITY;
        f %= UNITY;
        self.attach_fraction(f);
        Ok(false)
    }

    // 453
    fn attach_fraction(&mut self, f: i32) {
        if self.cur_val >= 0o40000 {
            self.arith_error = true;
        } else {
            self.cur_val = self.cur_val.wrapping_mul(UNITY).wrapping_add(f);
        }
    }

    // 461
    pub fn scan_glue(&mut self, level: i32) -> R {
        let mu = level == MU_VAL;
        let negative = self.scan_signs()?;
        if self.cur_cmd >= MIN_INTERNAL && self.cur_cmd <= MAX_INTERNAL {
            self.scan_something_internal(level, negative)?;
            if self.cur_val_level >= GLUE_VAL {
                if self.cur_val_level != level {
                    self.mu_error()?;
                }
                return Ok(());
            }
            if self.cur_val_level == INT_VAL {
                self.scan_dimen(mu, false, true)?;
            } else if level == MU_VAL {
                self.mu_error()?;
            }
        } else {
            self.back_input()?;
            self.scan_dimen(mu, false, false)?;
            if negative {
                self.cur_val = self.cur_val.wrapping_neg();
            }
        }
        // 462
        let q = self.new_spec(ZERO_GLUE);
        self.set_width(q, self.cur_val);
        if self.scan_keyword("plus")? {
            self.scan_dimen(mu, true, false)?;
            self.set_stretch(q, self.cur_val);
            self.set_stretch_order(q, self.cur_order);
        }
        if self.scan_keyword("minus")? {
            self.scan_dimen(mu, true, false)?;
            self.set_shrink(q, self.cur_val);
            self.set_shrink_order(q, self.cur_order);
        }
        self.cur_val = q;
        Ok(())
    }

    // 463
    pub fn scan_rule_spec(&mut self) -> R<i32> {
        let q = self.new_rule();
        if self.cur_cmd == VRULE {
            self.set_width(q, DEFAULT_RULE);
        } else {
            self.set_height(q, DEFAULT_RULE);
            self.set_depth(q, 0);
        }
        loop {
            if self.scan_keyword("width")? {
                self.scan_normal_dimen()?;
                self.set_width(q, self.cur_val);
            } else if self.scan_keyword("height")? {
                self.scan_normal_dimen()?;
                self.set_height(q, self.cur_val);
            } else if self.scan_keyword("depth")? {
                self.scan_normal_dimen()?;
                self.set_depth(q, self.cur_val);
            } else {
                return Ok(q);
            }
        }
    }
}
