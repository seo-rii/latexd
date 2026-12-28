//! Printing to the terminal, the log, `\write` files, the string pool and the
//! buffer for error context lines (part 5).

use crate::constants::*;
use crate::state::*;

const NEW_LINE_BYTE: u8 = b'\n';

impl Engine {
    /// 57
    pub fn print_ln(&mut self) {
        match self.selector {
            TERM_AND_LOG => {
                self.term_out.push(NEW_LINE_BYTE);
                self.log_file.push(NEW_LINE_BYTE);
                self.term_offset = 0;
                self.file_offset = 0;
            }
            LOG_ONLY => {
                self.log_file.push(NEW_LINE_BYTE);
                self.file_offset = 0;
            }
            TERM_ONLY => {
                self.term_out.push(NEW_LINE_BYTE);
                self.term_offset = 0;
            }
            NO_PRINT | PSEUDO | NEW_STRING => {}
            _ => self.print_to_write_file(NEW_LINE_BYTE),
        }
    }

    /// Sends one byte to the `\write` file that `selector` names.
    fn print_to_write_file(&mut self, byte: u8) {
        let file = self.write_file.get_mut(self.selector as usize);
        if let Some(Some(file)) = file {
            file.data.push(byte);
        }
    }

    /// 58
    pub fn print_char(&mut self, s: i32) {
        // 244
        if s == self.new_line_char() && self.selector < PSEUDO {
            self.print_ln();
            return;
        }
        self.print_plain_char(s);
    }

    /// The rest of section 58: `print_char` while `new_line_char` is disabled.
    fn print_plain_char(&mut self, s: i32) {
        let byte = s as u8;
        let max_print_line = self.config.max_print_line;
        match self.selector {
            TERM_AND_LOG => {
                self.term_out.push(byte);
                self.log_file.push(byte);
                self.term_offset += 1;
                self.file_offset += 1;
                if self.term_offset == max_print_line {
                    self.term_out.push(NEW_LINE_BYTE);
                    self.term_offset = 0;
                }
                if self.file_offset == max_print_line {
                    self.log_file.push(NEW_LINE_BYTE);
                    self.file_offset = 0;
                }
            }
            LOG_ONLY => {
                self.log_file.push(byte);
                self.file_offset += 1;
                if self.file_offset == max_print_line {
                    self.print_ln();
                }
            }
            TERM_ONLY => {
                self.term_out.push(byte);
                self.term_offset += 1;
                if self.term_offset == max_print_line {
                    self.print_ln();
                }
            }
            NO_PRINT => {}
            PSEUDO => {
                if self.tally < self.trick_count {
                    let error_line = self.config.error_line as usize;
                    if self.trick_buf.len() < error_line {
                        self.trick_buf.resize(error_line, 0);
                    }
                    self.trick_buf[self.tally as usize % error_line] = byte;
                }
            }
            NEW_STRING => self.append_char(s),
            _ => self.print_to_write_file(byte),
        }
        self.tally = self.tally.wrapping_add(1);
    }

    /// 59
    pub fn print(&mut self, s: i32) {
        if s < 0 || s >= self.str_ptr {
            self.print_s("???");
            return;
        }
        if s < 256 {
            if self.selector > PSEUDO {
                // Characters go into strings unexpanded.
                self.print_char(s);
                return;
            }
            if s == self.new_line_char() && self.selector < PSEUDO {
                self.print_ln();
                return;
            }
            for j in self.str_start.get(s)..self.str_start.get(s + 1) {
                self.print_plain_char(i32::from(self.str_pool.get(j)));
            }
            return;
        }
        for j in self.str_start.get(s)..self.str_start.get(s + 1) {
            self.print_char(i32::from(self.str_pool.get(j)));
        }
    }

    /// 60
    pub fn slow_print(&mut self, s: i32) {
        if s >= self.str_ptr || s < 256 {
            self.print(s);
        } else {
            for j in self.str_start.get(s)..self.str_start.get(s + 1) {
                self.print(i32::from(self.str_pool.get(j)));
            }
        }
    }

    /// 62
    pub fn print_nl(&mut self, s: &str) {
        // A smaller `selector` is a stream of `\openout` (for `\showstream`).
        if self.selector < NO_PRINT
            || (self.term_offset > 0 && self.selector % 2 != 0)
            || (self.file_offset > 0 && self.selector >= LOG_ONLY)
        {
            self.print_ln();
        }
        self.print_s(s);
    }

    /// The first half of section 63.
    fn print_escape_char(&mut self) {
        // 243
        let c = self.escape_char();
        if (0..256).contains(&c) {
            self.print(c);
        }
    }

    /// 63
    pub fn print_esc(&mut self, s: &str) {
        self.print_escape_char();
        self.print_bytes(s.as_bytes());
    }

    /// 64
    pub fn print_the_digs(&mut self, k: i32) {
        for k in (0..k as usize).rev() {
            let digit = self.dig[k];
            if digit < 10 {
                self.print_char(i32::from(b'0') + digit);
            } else {
                self.print_char(i32::from(b'A') - 10 + digit);
            }
        }
    }

    /// 65
    pub fn print_int(&mut self, n: i32) {
        let mut n = n;
        let mut k = 0;
        if n < 0 {
            self.print_char(i32::from(b'-'));
            if n > -100_000_000 {
                n = -n;
            } else {
                let mut m = -1 - n;
                n = m / 10;
                m = m % 10 + 1;
                k = 1;
                if m < 10 {
                    self.dig[0] = m;
                } else {
                    self.dig[0] = 0;
                    n += 1;
                }
            }
        }
        loop {
            self.dig[k] = n % 10;
            n /= 10;
            k += 1;
            if n == 0 {
                break;
            }
        }
        self.print_the_digs(k as i32);
    }

    /// 66
    pub fn print_two(&mut self, n: i32) {
        let n = (n.unsigned_abs() % 100) as i32;
        self.print_char(i32::from(b'0') + n / 10);
        self.print_char(i32::from(b'0') + n % 10);
    }

    /// 67
    pub fn print_hex(&mut self, n: i32) {
        let mut n = n;
        let mut k = 0;
        self.print_char(i32::from(b'"'));
        loop {
            self.dig[k] = n % 16;
            n /= 16;
            k += 1;
            if n == 0 {
                break;
            }
        }
        self.print_the_digs(k as i32);
    }

    /// 69
    pub fn print_roman_int(&mut self, n: i32) {
        const PUZZLE: &[u8] = b"m2d5c2l5x2v5i";
        let char_at = |k: usize| i32::from(PUZZLE[k]);
        let digit_at = |k: usize| i32::from(PUZZLE[k] - b'0');
        let mut n = n;
        let mut j = 0;
        let mut v = 1000;
        loop {
            while n >= v {
                self.print_char(char_at(j));
                n -= v;
            }
            if n <= 0 {
                return;
            }
            let mut k = j + 2;
            let mut u = v / digit_at(k - 1);
            if PUZZLE[k - 1] == b'2' {
                k += 2;
                u /= digit_at(k - 1);
            }
            if n + u >= v {
                self.print_char(char_at(k));
                n += u;
            } else {
                j += 2;
                v /= digit_at(j - 1);
            }
        }
    }

    /// 70
    pub fn print_current_string(&mut self) {
        for j in self.str_start.get(self.str_ptr)..self.pool_ptr {
            self.print_char(i32::from(self.str_pool.get(j)));
        }
    }

    /// Prints a string literal of the program (`print("...")`). Characters go through `print_char`.
    pub fn print_s(&mut self, s: &str) {
        for c in s.bytes() {
            self.print_char(i32::from(c));
        }
    }

    /// `print_esc(s)` for a string number.
    pub fn print_esc_num(&mut self, s: i32) {
        self.print_escape_char();
        self.slow_print(s);
    }

    /// 73: starts an error message.
    pub fn print_err(&mut self, s: &str) {
        self.print_nl("");
        self.message_start = self.log_file.len();
        self.print_s("! ");
        self.print_s(s);
    }

    /// Prints bytes of the document as `slow_print` does.
    pub fn print_bytes(&mut self, s: &[u8]) {
        for &c in s {
            self.print(i32::from(c));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An engine that prints to the terminal only.
    fn engine() -> Box<Engine> {
        let config = Config {
            eight_bit: false,
            max_print_line: 72,
            error_line: 64,
            ..Config::default()
        };
        let mut e = Engine::blank(config, None);
        e.get_strings_started();
        e.set_int_par(NEW_LINE_CHAR_CODE, -1);
        e.set_int_par(ESCAPE_CHAR_CODE, i32::from(b'\\'));
        e.selector = TERM_ONLY;
        e
    }

    fn printed(e: &mut Engine, print: impl FnOnce(&mut Engine)) -> String {
        e.term_out.clear();
        e.term_offset = 0;
        print(e);
        String::from_utf8(std::mem::take(&mut e.term_out)).unwrap()
    }

    #[test]
    fn integers_are_printed_in_all_formats() {
        let mut e = engine();
        for n in [
            0,
            7,
            -1,
            1234,
            -99_999_999,
            -100_000_000,
            i32::MAX,
            i32::MIN,
        ] {
            assert_eq!(printed(&mut e, |e| e.print_int(n)), n.to_string());
        }
        assert_eq!(
            printed(&mut e, |e| e.print_int(-2_147_483_639)),
            "-2147483639"
        );
        assert_eq!(printed(&mut e, |e| e.print_two(-1905)), "05");
        assert_eq!(printed(&mut e, |e| e.print_hex(0x26A)), "\"26A");
        assert_eq!(printed(&mut e, |e| e.print_hex(0)), "\"0");
        for (n, roman) in [
            (1990, "mcmxc"),
            (4, "iv"),
            (89, "lxxxix"),
            (2948, "mmcmxlviii"),
            (0, ""),
            (-5, ""),
        ] {
            assert_eq!(printed(&mut e, |e| e.print_roman_int(n)), roman);
        }
    }

    #[test]
    fn unprintable_characters_and_new_lines() {
        let mut e = engine();
        assert_eq!(printed(&mut e, |e| e.print(1)), "^^A");
        assert_eq!(printed(&mut e, |e| e.print_char(1)), "\u{1}");
        assert_eq!(printed(&mut e, |e| e.print(-1)), "???");
        e.set_int_par(NEW_LINE_CHAR_CODE, i32::from(b'^'));
        assert_eq!(printed(&mut e, |e| e.print(1)), "^^A");
        assert_eq!(printed(&mut e, |e| e.print(i32::from(b'^'))), "\n");
        assert_eq!(printed(&mut e, |e| e.print_s("a^b")), "a\nb");
        e.set_int_par(NEW_LINE_CHAR_CODE, i32::from(b'\\'));
        assert_eq!(printed(&mut e, |e| e.print_esc("relax")), "\nrelax");
        e.selector = NEW_STRING;
        e.print(1);
        e.print_esc("x");
        e.selector = TERM_ONLY;
        let s = e.make_string();
        assert_eq!(e.str_bytes(s), b"\x01\\x");
        e.set_int_par(NEW_LINE_CHAR_CODE, -1);
        assert_eq!(printed(&mut e, |e| e.slow_print(s)), "^^A\\x");
    }

    #[test]
    fn long_lines_are_broken() {
        let mut e = engine();
        e.selector = TERM_AND_LOG;
        e.log_file.clear();
        e.file_offset = 70;
        let text = printed(&mut e, |e| {
            e.print_s(&"x".repeat(73));
            e.print_nl("y");
        });
        assert_eq!(text, format!("{}\nx\ny", "x".repeat(72)));
        assert_eq!(e.log_file, format!("xx\n{}\ny", "x".repeat(71)).as_bytes());
    }
}
