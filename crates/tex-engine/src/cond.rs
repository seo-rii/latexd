//! Conditional processing (part 28): `\if...`, `\else`, `\or`, `\fi`.

use crate::constants::*;
use crate::extcodes::*;
use crate::lines::Line;
use crate::state::*;

/// The line in the second word of the record of an outer conditional.
pub(crate) fn line_in_condition(word: Word) -> Line {
    Line {
        number: word.lh(),
        file: word.rh() as u32,
    }
}

impl Engine {
    // 494
    pub fn pass_text(&mut self) -> R {
        let save_scanner_status = self.scanner_status;
        self.scanner_status = SKIPPING;
        let mut l = 0;
        self.skip_line = self.current_line();
        loop {
            self.get_next()?;
            if self.cur_cmd == FI_OR_ELSE {
                if l == 0 {
                    break;
                }
                if self.cur_chr == FI_CODE {
                    l -= 1;
                }
            } else if self.cur_cmd == IF_TEST {
                l += 1;
            }
        }
        self.scanner_status = save_scanner_status;
        if self.tracing_ifs() > 0 {
            self.show_cur_cmd_chr();
        }
        Ok(())
    }

    // 495
    fn push_condition(&mut self) {
        let p = self.get_node(IF_NODE_SIZE);
        self.set_link(p, self.cond_ptr);
        self.set_type(p, self.if_limit);
        self.set_subtype(p, self.cur_if);
        self.set_condition_line(p, self.if_line);
        self.cond_ptr = p;
        self.cur_if = self.cur_chr;
        self.if_limit = IF_CODE;
        self.if_line = self.current_line();
    }

    /// The line of an outer conditional.
    pub(crate) fn condition_line(&self, p: Ptr) -> Line {
        line_in_condition(self.mem.get(p + 1))
    }

    pub(crate) fn set_condition_line(&mut self, p: Ptr, line: Line) {
        self.mem.set(p + 1, Word::hh(line.file as i32, line.number));
    }

    // 496
    pub(crate) fn pop_condition(&mut self) {
        self.note_condition_end();
        let p = self.cond_ptr;
        self.if_line = self.condition_line(p);
        self.cur_if = self.subtype(p);
        self.if_limit = self.type_(p);
        self.cond_ptr = self.link(p);
        self.free_node(p, IF_NODE_SIZE);
    }

    // 497
    pub fn change_if_limit(&mut self, l: i32, p: i32) -> R {
        if p == self.cond_ptr {
            self.if_limit = l;
            return Ok(());
        }
        let mut q = self.cond_ptr;
        loop {
            if q == NULL {
                return self.confusion("if");
            }
            if self.link(q) == p {
                self.set_type(q, l);
                return Ok(());
            }
            q = self.link(q);
        }
    }

    // 498
    pub fn conditional(&mut self) -> R {
        if self.tracing_ifs() > 0 && self.tracing_commands() <= 1 {
            self.show_cur_cmd_chr();
        }
        let this_if = self.cur_chr % UNLESS_CODE;
        let reversed = self.cur_chr >= UNLESS_CODE;
        self.push_condition();
        let save_cond_ptr = self.cond_ptr;
        // 501
        let b = match this_if {
            IF_CHAR_CODE | IF_CAT_CODE => self.test_characters(this_if)?,
            IF_INT_CODE | IF_DIM_CODE | IF_PDF_ABS_NUM_CODE | IF_PDF_ABS_DIM_CODE => {
                self.test_relation(this_if)?
            }
            IF_ODD_CODE => {
                // 504
                self.scan_int()?;
                self.cur_val % 2 != 0
            }
            IF_VMODE_CODE => self.cur_list.mode.abs() == VMODE,
            IF_HMODE_CODE => self.cur_list.mode.abs() == HMODE,
            IF_MMODE_CODE => self.cur_list.mode.abs() == MMODE,
            IF_INNER_CODE => self.cur_list.mode < 0,
            IF_VOID_CODE | IF_HBOX_CODE | IF_VBOX_CODE => {
                // 505
                self.scan_register_num()?;
                let p = self.box_(self.cur_val);
                if this_if == IF_VOID_CODE {
                    p == NULL
                } else if p == NULL {
                    false
                } else if this_if == IF_HBOX_CODE {
                    self.type_(p) == HLIST_NODE
                } else {
                    self.type_(p) == VLIST_NODE
                }
            }
            IFX_CODE => self.test_tokens()?,
            IF_EOF_CODE => {
                self.scan_four_bit_int()?;
                self.read_open[self.cur_val as usize] == CLOSED
            }
            IF_TRUE_CODE => true,
            IF_FALSE_CODE => false,
            IF_DEF_CODE => {
                self.get_unchecked_token()?;
                self.cur_cmd != UNDEFINED_CS
            }
            IF_CS_CODE => self.test_control_sequence_name()?,
            IF_FONT_CHAR_CODE => {
                self.scan_font_ident()?;
                let f = self.cur_val;
                self.scan_char_num()?;
                self.test_font_char(f, self.cur_val)
            }
            IF_IN_CSNAME_CODE => self.in_csname > 0,
            IF_PDF_PRIMITIVE_CODE => {
                self.get_unchecked_token()?;
                self.primitive_meaning(self.cur_cs) == Some((self.cur_cmd, self.cur_chr))
            }
            _ => return self.select_case(save_cond_ptr),
        };
        let b = b != reversed;
        if self.tracing_commands() > 1 {
            // 502
            self.begin_diagnostic();
            self.print_s(if b { "{true}" } else { "{false}" });
            self.end_diagnostic(false);
        }
        if b {
            return self.change_if_limit(ELSE_CODE, save_cond_ptr);
        }
        // 500
        loop {
            self.pass_text()?;
            if self.cond_ptr == save_cond_ptr {
                if self.cur_chr != OR_CODE {
                    break;
                }
                self.print_err("Extra ");
                self.print_esc("or");
                self.help(&["I'm ignoring this; it doesn't match any \\if."]);
                self.error()?;
            } else if self.cur_chr == FI_CODE {
                self.pop_condition();
            }
        }
        self.end_skipping();
        Ok(())
    }

    /// 498: the part behind the label `common_ending`.
    fn end_skipping(&mut self) {
        if self.cur_chr == FI_CODE {
            self.pop_condition();
        } else {
            self.if_limit = FI_CODE;
        }
    }

    /// The next token; it may be the name of an `\outer` macro.
    fn get_unchecked_token(&mut self) -> R {
        let save_scanner_status = self.scanner_status;
        self.scanner_status = NORMAL;
        self.get_next()?;
        self.scanner_status = save_scanner_status;
        Ok(())
    }

    /// `\ifcsname`: unlike `\csname`, it does not define an unknown name.
    fn test_control_sequence_name(&mut self) -> R<bool> {
        let name = self.scan_control_sequence_name()?;
        let cs = self.find_control_sequence(name.length);
        #[cfg(feature = "luatex")]
        if self.config.program == crate::Program::LuaTex {
            self.last_named_cs = Some(cs);
        }
        Ok(self.eq_type(cs) != UNDEFINED_CS)
    }

    // 503
    fn test_relation(&mut self, this_if: i32) -> R<bool> {
        self.scan_int_or_dimen(this_if)?;
        let n = self.cur_val;
        self.next_non_blank()?;
        let r = if self.cur_tok >= OTHER_TOKEN + i32::from(b'<')
            && self.cur_tok <= OTHER_TOKEN + i32::from(b'>')
        {
            self.cur_tok - OTHER_TOKEN
        } else {
            self.print_err("Missing = inserted for ");
            self.print_cmd_chr(IF_TEST, this_if);
            self.help(&["I was expecting to see `<', `=', or `>'. Didn't."]);
            self.back_error()?;
            i32::from(b'=')
        };
        self.scan_int_or_dimen(this_if)?;
        Ok(if r == i32::from(b'<') {
            n < self.cur_val
        } else if r == i32::from(b'=') {
            n == self.cur_val
        } else {
            n > self.cur_val
        })
    }

    fn scan_int_or_dimen(&mut self, this_if: i32) -> R {
        if matches!(this_if, IF_INT_CODE | IF_PDF_ABS_NUM_CODE) {
            self.scan_int()?;
        } else {
            self.scan_normal_dimen()?;
        }
        if matches!(this_if, IF_PDF_ABS_NUM_CODE | IF_PDF_ABS_DIM_CODE) {
            self.cur_val = self.cur_val.wrapping_abs();
        }
        Ok(())
    }

    // 506
    pub fn get_x_token_or_active_char(&mut self) -> R {
        self.get_x_token()?;
        if self.cur_cmd == RELAX && self.cur_chr == NO_EXPAND_FLAG {
            // The book needs no test here: its other control sequences are above 255.
            if let Some(c) = self.active_character(self.cur_tok - CS_TOKEN_FLAG) {
                self.cur_cmd = ACTIVE_CHAR;
                self.cur_chr = c;
            }
        }
        Ok(())
    }

    // 506
    fn test_characters(&mut self, this_if: i32) -> R<bool> {
        self.get_x_token_or_active_char()?;
        let (m, n) = self.character_or_relax();
        self.get_x_token_or_active_char()?;
        (self.cur_cmd, self.cur_chr) = self.character_or_relax();
        Ok(if this_if == IF_CHAR_CODE {
            n == self.cur_chr
        } else {
            m == self.cur_cmd
        })
    }

    /// 506: category and character code of the current token; anything that is
    /// not a character counts as `relax` and `NO_CHAR`.
    fn character_or_relax(&self) -> (i32, i32) {
        if self.cur_cmd > ACTIVE_CHAR || self.cur_chr > MAX_CHAR {
            (RELAX, NO_CHAR)
        } else {
            (self.cur_cmd, self.cur_chr)
        }
    }

    // 507
    fn test_tokens(&mut self) -> R<bool> {
        let save_scanner_status = self.scanner_status;
        self.scanner_status = NORMAL;
        self.get_next()?;
        let n = self.cur_cs;
        let (p, q) = (self.cur_cmd, self.cur_chr);
        self.get_next()?;
        let b = if self.cur_cmd != p {
            false
        } else if self.cur_cmd < CALL {
            self.cur_chr == q
        } else {
            // 508
            let mut p = self.link(self.cur_chr);
            let mut q = self.link(self.equiv(n));
            if p == q {
                true
            } else {
                while p != NULL && q != NULL {
                    self.use_line_digit(self.origin(p));
                    self.use_line_digit(self.origin(q));
                    if self.info(p) != self.info(q) {
                        p = NULL;
                    } else {
                        p = self.link(p);
                        q = self.link(q);
                    }
                }
                p == NULL && q == NULL
            }
        };
        self.scanner_status = save_scanner_status;
        Ok(b)
    }

    // 509
    fn select_case(&mut self, save_cond_ptr: Ptr) -> R {
        self.scan_int()?;
        let mut n = self.cur_val;
        if self.tracing_commands() > 1 {
            self.begin_diagnostic();
            self.print_s("{case ");
            self.print_int(n);
            self.print_char(i32::from(b'}'));
            self.end_diagnostic(false);
        }
        while n != 0 {
            self.pass_text()?;
            if self.cond_ptr == save_cond_ptr {
                if self.cur_chr == OR_CODE {
                    n = n.wrapping_sub(1);
                } else {
                    self.end_skipping();
                    return Ok(());
                }
            } else if self.cur_chr == FI_CODE {
                self.pop_condition();
            }
        }
        self.change_if_limit(OR_CODE, save_cond_ptr)
    }
}
