//! Building token lists: `\the`, the conversions like `\number`, macro
//! definitions, balanced texts and `\read` (part 27 of the book).

use crate::constants::*;
use crate::extcodes::*;
use crate::files::LineSource;
use crate::state::*;
use crate::strings::EMPTY_STRING;
use crate::xetexcodes::*;

const SPACE: i32 = b' ' as i32;

impl Engine {
    /// 464. The tokens get the origin `cur_org`.
    pub fn str_toks(&mut self, b: i32) -> i32 {
        let mut p = TEMP_HEAD;
        self.set_link(p, NULL);
        let mut k = b;
        while k < self.pool_ptr {
            let (c, next) = self.pool_character(k);
            let t = if c == SPACE {
                SPACE_TOKEN
            } else {
                OTHER_TOKEN + c
            };
            p = self.store_token_after(p, t, self.cur_org);
            k = next;
        }
        self.pool_ptr = b;
        p
    }

    /// 465
    pub fn the_toks(&mut self) -> R<i32> {
        // Tokens made here get the origin of the command that asked for them.
        let org = self.cur_org;
        self.get_x_token()?;
        if self.cur_cmd == LAST_ITEM && self.cur_chr == INPUT_LINE_NO_CODE {
            self.cur_org = org;
            return Ok(self.line_number_tokens());
        }
        self.scan_something_internal(TOK_VAL, false)?;
        self.cur_org = org;
        if self.cur_val_level >= IDENT_VAL {
            // 466
            let mut p = TEMP_HEAD;
            self.set_link(p, NULL);
            if self.cur_val_level == IDENT_VAL {
                p = self.store_token_after(p, CS_TOKEN_FLAG + self.cur_val, org);
            } else if self.cur_val != NULL {
                let mut r = self.link(self.cur_val);
                while r != NULL {
                    p = self.store_token_after(p, self.info(r), self.origin(r));
                    r = self.link(r);
                }
            }
            return Ok(p);
        }
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        let b = self.pool_ptr;
        match self.cur_val_level {
            INT_VAL => self.print_int(self.cur_val),
            DIMEN_VAL => {
                self.print_scaled(self.cur_val);
                self.print_s("pt");
            }
            GLUE_VAL => {
                self.print_spec(self.cur_val, "pt");
                self.delete_glue_ref(self.cur_val);
            }
            _ => {
                self.print_spec(self.cur_val, "mu");
                self.delete_glue_ref(self.cur_val);
            }
        }
        self.selector = old_setting;
        Ok(self.str_toks(b))
    }

    /// 467
    pub fn ins_the_toks(&mut self) -> R {
        let tail = self.tokens_of_the()?;
        self.set_link(GARBAGE, tail);
        self.ins_list(self.link(TEMP_HEAD))
    }

    /// 470
    pub fn conv_toks(&mut self) -> R {
        let c = self.cur_chr;
        #[cfg(feature = "luatex")]
        if c >= crate::luatex::SLOT_BASE {
            return self.call_lua_slot(c - crate::luatex::SLOT_BASE);
        } else if crate::luatex::CONVERSIONS.contains(&c) {
            return self.lua_convert(c);
        }
        if (PDFTEX_REVISION_CODE..EXPANDED_CODE).contains(&c) {
            return self.convert_pdf();
        }
        let org = self.cur_org;
        if c == EXPANDED_CODE {
            return self.insert_expanded_text();
        }
        #[cfg(feature = "opentype")]
        if c == crate::nativefont::GLYPH_NAME {
            let name = self.scan_glyph_name()?;
            self.cur_org = org;
            let b = self.pool_ptr;
            for byte in name.bytes() {
                self.append_byte(byte);
            }
            let tail = self.str_toks(b);
            self.set_link(GARBAGE, tail);
            return self.ins_list(self.link(TEMP_HEAD));
        }
        if c == UCHARCAT_CODE {
            // Unlike a string conversion, the result is one token whose
            // category does not depend on the current category table.
            self.scan_char_num()?;
            let ch = self.cur_val;
            self.scan_int()?;
            let token = match self.cur_val {
                ACTIVE_CHAR => CS_TOKEN_FLAG + self.active_control_sequence(ch),
                cat @ (1..=4 | 6..=8 | 10..=12) => (cat << CHAR_BITS) + ch,
                _ => {
                    self.print_err("Invalid code (");
                    self.print_int(self.cur_val);
                    self.print_s("), should be in the ranges 1..4, 6..8, 10..13");
                    self.help(&["I'm going to use 12 instead of that illegal code value."]);
                    self.error()?;
                    OTHER_TOKEN + ch
                }
            };
            let p = self.store_token_after(TEMP_HEAD, token, org);
            self.set_link(GARBAGE, p);
            return self.ins_list(p);
        }
        // 471
        match c {
            NUMBER_CODE | ROMAN_NUMERAL_CODE => {
                self.scan_int()?;
                self.cur_org = org;
            }
            STRING_CODE | MEANING_CODE => {
                let save_scanner_status = self.scanner_status;
                self.scanner_status = NORMAL;
                self.get_token()?;
                self.scanner_status = save_scanner_status;
            }
            FONT_NAME_CODE => {
                self.scan_font_ident()?;
                self.cur_org = org;
            }
            ETEX_REVISION_CODE | XETEX_REVISION_CODE => {}
            UCHAR_CODE => {
                self.scan_char_num()?;
                self.cur_org = org;
            }
            _ => {
                if self.job_name == 0 {
                    self.open_log_file()?;
                }
            }
        }
        #[cfg(feature = "luatex")]
        let processed_name = if c == JOB_NAME_CODE {
            self.lua_string_callback(crate::luatex::PROCESS_JOBNAME, 0)?
        } else {
            None
        };
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        let b = self.pool_ptr;
        // 472
        match c {
            NUMBER_CODE => self.print_int(self.cur_val),
            ROMAN_NUMERAL_CODE => self.print_roman_int(self.cur_val),
            STRING_CODE => {
                if self.cur_cs != 0 {
                    self.sprint_cs(self.cur_cs);
                } else {
                    self.print_char(self.cur_chr);
                }
            }
            MEANING_CODE => self.print_meaning(),
            ETEX_REVISION_CODE => self.print_s(ETEX_REVISION),
            XETEX_REVISION_CODE => self.print_s(XETEX_REVISION),
            UCHAR_CODE => self.append_char(self.cur_val),
            FONT_NAME_CODE => {
                let font = self.fnt(self.cur_val);
                let (name, size, dsize) = (font.name, font.size, font.dsize);
                self.print(name);
                if size != dsize {
                    self.print_s(" at ");
                    self.print_scaled(size);
                    self.print_s("pt");
                }
            }
            #[cfg(feature = "luatex")]
            JOB_NAME_CODE if processed_name.is_some() => {
                for byte in processed_name.unwrap().bytes() {
                    self.append_byte(byte);
                }
            }
            // A name with spaces stays one name in `\input\jobname`.
            _ => self.print_file_name(self.job_name, EMPTY_STRING, EMPTY_STRING),
        }
        self.selector = old_setting;
        let tail = self.str_toks(b);
        self.set_link(GARBAGE, tail);
        self.ins_list(self.link(TEMP_HEAD))
    }

    /// 473
    pub fn scan_toks(&mut self, macro_def: bool, xpand: bool) -> R<i32> {
        self.scanner_status = if macro_def { DEFINING } else { ABSORBING };
        self.warning_index = self.cur_cs;
        self.def_ref = self.get_avail();
        self.set_token_ref_count(self.def_ref, NULL);
        let mut p = self.def_ref;
        let mut hash_brace = 0;
        let mut hash_brace_org = 0;
        let mut t = ZERO_TOKEN;
        let mut has_body = true;
        if macro_def {
            // 474
            loop {
                self.get_token()?;
                if self.cur_tok < RIGHT_BRACE_LIMIT {
                    p = self.store_token_after(p, END_MATCH_TOKEN, self.cur_org);
                    if self.cur_cmd == RIGHT_BRACE {
                        // 475
                        self.print_err("Missing { inserted");
                        self.align_state += 1;
                        self.help(&[
                            "Where was the left brace? You said something like `\\def\\a}',",
                            "which I'm going to interpret as `\\def\\a{}'.",
                        ]);
                        self.error()?;
                        has_body = false;
                    }
                    break;
                }
                if self.cur_cmd == MAC_PARAM {
                    // 476
                    let s = MATCH_TOKEN + self.cur_chr;
                    self.get_token()?;
                    if self.cur_tok < LEFT_BRACE_LIMIT {
                        hash_brace = self.cur_tok;
                        hash_brace_org = self.cur_org;
                        p = self.store_token_after(p, self.cur_tok, self.cur_org);
                        p = self.store_token_after(p, END_MATCH_TOKEN, self.cur_org);
                        break;
                    }
                    if t == ZERO_TOKEN + 9 {
                        self.print_err("You already have nine parameters");
                        self.help(&[
                            "I'm going to ignore the # sign you just used,",
                            "as well as the token that followed it.",
                        ]);
                        self.error()?;
                        continue;
                    }
                    t += 1;
                    if self.cur_tok != t {
                        self.print_err("Parameters must be numbered consecutively");
                        self.help(&[
                            "I've inserted the digit you should have used after the #.",
                            "Type `1' to delete what you did use.",
                        ]);
                        self.back_error()?;
                    }
                    self.cur_tok = s;
                }
                p = self.store_token_after(p, self.cur_tok, self.cur_org);
            }
        } else {
            self.scan_left_brace()?;
        }
        if has_body {
            p = self.scan_toks_body(p, t, macro_def, xpand)?;
        }
        // `found:` in the book
        self.scanner_status = NORMAL;
        if hash_brace != 0 {
            p = self.store_token_after(p, hash_brace, hash_brace_org);
        }
        Ok(p)
    }

    /// 477: scans tokens up to the matching right brace, stores them behind `p`
    /// and returns the new tail. `t` is the token of the highest parameter number.
    fn scan_toks_body(&mut self, mut p: Ptr, t: i32, macro_def: bool, xpand: bool) -> R<Ptr> {
        let mut unbalance = 1;
        loop {
            if xpand {
                // 478
                loop {
                    self.get_next()?;
                    if self.cur_cmd <= MAX_COMMAND {
                        break;
                    }
                    if self.is_protected_macro(self.cur_cmd, self.cur_chr) {
                        self.cur_cmd = RELAX;
                        self.cur_chr = NO_EXPAND_FLAG;
                        break;
                    }
                    if self.cur_cmd != THE {
                        self.expand()?;
                    } else {
                        let q = self.tokens_of_the()?;
                        let list = self.link(TEMP_HEAD);
                        if list != NULL {
                            self.set_link(p, list);
                            p = q;
                        }
                    }
                }
                self.x_token()?;
            } else {
                self.get_token()?;
            }
            self.keep_line_digit();
            if self.cur_tok < RIGHT_BRACE_LIMIT {
                if self.cur_cmd < RIGHT_BRACE {
                    unbalance += 1;
                } else {
                    unbalance -= 1;
                    if unbalance == 0 {
                        return Ok(p);
                    }
                }
            } else if self.cur_cmd == MAC_PARAM && macro_def {
                // 479
                let (s, s_org) = (self.cur_tok, self.cur_org);
                if xpand {
                    self.get_x_token()?;
                } else {
                    self.get_token()?;
                }
                if self.cur_cmd != MAC_PARAM {
                    if self.cur_tok <= ZERO_TOKEN || self.cur_tok > t {
                        self.print_err("Illegal parameter number in definition of ");
                        self.sprint_cs(self.warning_index);
                        self.help(&[
                            "You meant to type ## instead of #, right?",
                            "Or maybe a } was forgotten somewhere earlier, and things",
                            "are all screwed up? I'm going to assume that you meant ##.",
                        ]);
                        self.back_error()?;
                        self.cur_tok = s;
                        self.cur_org = s_org;
                    } else {
                        self.cur_tok = OUT_PARAM_TOKEN - i32::from(b'0') + self.cur_chr;
                    }
                }
            }
            p = self.store_token_after(p, self.cur_tok, self.cur_org);
        }
    }

    /// 482. With `as_characters`, the text of the line is not split into tokens.
    pub fn read_toks(&mut self, n: i32, r: i32, as_characters: bool) -> R {
        let mut n = n;
        self.scanner_status = DEFINING;
        self.warning_index = r;
        self.def_ref = self.get_avail();
        self.set_token_ref_count(self.def_ref, NULL);
        let mut p = self.def_ref;
        p = self.store_token_after(p, END_MATCH_TOKEN, 0);
        let m = if (0..=15).contains(&n) { n } else { 16 };
        let s = self.align_state;
        self.align_state = 1_000_000;
        loop {
            // 483
            self.begin_file_reading()?;
            self.cur_input.name = m + 1;
            let source = LineSource::Read(m);
            match self.read_open[m as usize] {
                CLOSED => {
                    // 484
                    if self.answers_itself() {
                        self.record_question();
                        self.last = self.first;
                    } else if self.interaction <= NONSTOP_MODE {
                        return self
                            .fatal_error("*** (cannot \\read from terminal in nonstop modes)");
                    } else {
                        if n < 0 {
                            self.print_s("");
                        } else {
                            self.print_ln();
                            self.sprint_cs(r);
                            self.print_s("=");
                            n = -1;
                        }
                        self.term_input()?;
                    }
                }
                JUST_OPEN => {
                    // 485
                    if self.input_ln(source) {
                        self.read_open[m as usize] = NORMAL;
                    } else {
                        self.close_read_file(m);
                    }
                }
                _ => {
                    // 486
                    if !self.input_ln(source) {
                        self.close_read_file(m);
                        if self.align_state != 1_000_000 {
                            self.runaway();
                            self.print_err("File ended within ");
                            self.print_esc("read");
                            self.help(&["This \\read has unbalanced braces."]);
                            self.align_state = 1_000_000;
                            self.cur_input.limit = 0;
                            self.error()?;
                        }
                    }
                }
            }
            self.cur_input.limit = self.last;
            self.enter_new_line();
            self.cur_input.state = NEW_LINE;
            if as_characters {
                self.store_line_characters(p);
                self.end_file_reading();
                break;
            }
            loop {
                self.get_token()?;
                if self.cur_tok == 0 {
                    break;
                }
                if self.align_state < 1_000_000 {
                    // An unmatched `}` ends the line.
                    while self.cur_tok != 0 {
                        self.get_token()?;
                    }
                    self.align_state = 1_000_000;
                    break;
                }
                p = self.store_token_after(p, self.cur_tok, self.cur_org);
            }
            self.end_file_reading();
            if self.align_state == 1_000_000 {
                break;
            }
        }
        self.cur_val = self.def_ref;
        self.scanner_status = NORMAL;
        self.align_state = s;
        Ok(())
    }

    /// `a_close(read_file[m]); read_open[m]:=closed` (485, 486)
    fn close_read_file(&mut self, m: i32) {
        self.read_file[m as usize] = None;
        self.read_open[m as usize] = CLOSED;
    }
}
