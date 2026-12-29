//! Displaying token lists and meanings (part 20 and sections 295, 296, 306).

use crate::constants::*;
use crate::extcodes::*;
use crate::lines::is_line_origin;
use crate::state::*;

/// A length that no token list reaches.
const WHOLE_LIST: i32 = 10_000_000;

impl Engine {
    /// 292
    pub fn show_token_list(&mut self, p: i32, q: i32, l: i32) {
        const NINE: i32 = b'9' as i32;
        let mut p = p;
        // The character used in a `match`, and the highest parameter number.
        let mut match_chr = i32::from(b'#');
        let mut n = i32::from(b'0');
        self.tally = 0;
        let mut digits_noted = 0;
        while p != NULL && self.tally < l {
            if p == q {
                // 320, set_trick_count
                self.first_count = self.tally;
                self.trick_count =
                    self.tally + 1 + self.config.error_line - self.config.half_error_line;
                if self.trick_count < self.config.error_line {
                    self.trick_count = self.config.error_line;
                }
            }
            // 293
            if p < HI_BASE || p > self.mem_end {
                self.print_esc("CLOBBERED.");
                return;
            }
            let info = self.info(p);
            if digits_noted > 0 {
                digits_noted -= 1;
            } else if is_line_origin(self.origin(p)) {
                digits_noted = self.note_line_number_in_list(p, l == WHOLE_LIST) - 1;
            }
            if info >= CS_TOKEN_FLAG {
                self.print_cs(info - CS_TOKEN_FLAG);
            } else if info < 0 {
                self.print_esc("BAD.");
            } else {
                // 294
                let (m, c) = (info >> CHAR_BITS, info & CHAR_MASK);
                match m {
                    LEFT_BRACE | RIGHT_BRACE | MATH_SHIFT | TAB_MARK | SUP_MARK | SUB_MARK
                    | SPACER | LETTER | OTHER_CHAR => self.print_character(c),
                    MAC_PARAM => {
                        self.print_character(c);
                        self.print_character(c);
                    }
                    OUT_PARAM => {
                        self.print_character(match_chr);
                        if c <= 9 {
                            self.print_char(c + i32::from(b'0'));
                        } else {
                            self.print_char(i32::from(b'!'));
                            return;
                        }
                    }
                    MATCH => {
                        match_chr = c;
                        self.print_character(c);
                        n += 1;
                        self.print_char(n);
                        if n > NINE {
                            return;
                        }
                    }
                    END_MATCH if c == 0 => self.print_s("->"),
                    // `PROTECTED_TOKEN`
                    END_MATCH => {}
                    _ => self.print_esc("BAD."),
                }
            }
            p = self.link(p);
        }
        if p != NULL {
            self.print_esc("ETC.");
        }
    }

    /// 306
    pub fn runaway(&mut self) {
        if self.scanner_status <= SKIPPING {
            return;
        }
        self.print_nl("Runaway ");
        let p = match self.scanner_status {
            DEFINING => {
                self.print_s("definition");
                self.def_ref
            }
            MATCHING => {
                self.print_s("argument");
                TEMP_HEAD
            }
            ALIGNING => {
                self.print_s("preamble");
                HOLD_HEAD
            }
            _ => {
                self.print_s("text");
                self.def_ref
            }
        };
        self.print_char(i32::from(b'?'));
        self.print_ln();
        self.show_token_list(self.link(p), NULL, self.config.error_line - 10);
    }

    /// 295
    pub fn token_show(&mut self, p: i32) {
        if p != NULL {
            self.show_token_list(self.link(p), NULL, WHOLE_LIST);
        }
    }

    /// 296
    pub fn print_meaning(&mut self) {
        self.print_cmd_chr(self.cur_cmd, self.cur_chr);
        if self.cur_cmd >= CALL {
            self.print_char(i32::from(b':'));
            self.print_ln();
            self.token_show(self.cur_chr);
        } else if self.cur_cmd == TOP_BOT_MARK && self.cur_chr < MARKS_CODE {
            self.print_char(i32::from(b':'));
            self.print_ln();
            self.token_show(self.class_mark(0, self.cur_chr as usize));
        }
    }
}
