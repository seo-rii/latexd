//! The string pool: making, comparing and preloading strings (part 4).

use crate::constants::*;
use crate::state::*;

/// The empty string, made right after the 256 one-character strings.
pub const EMPTY_STRING: i32 = 256;

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

impl Engine {
    /// 43
    pub fn make_string(&mut self) -> i32 {
        self.str_ptr += 1;
        self.str_start.ensure(self.str_ptr);
        self.str_start.set(self.str_ptr, self.pool_ptr);
        self.str_ptr - 1
    }

    /// 45
    pub fn str_eq_buf(&mut self, s: i32, k: i32) -> bool {
        let name = self.str_bytes(s);
        let k = k as usize;
        self.buffer.get(k..k + name.len()) == Some(name)
    }

    /// 46
    pub fn str_eq_str(&self, s: i32, t: i32) -> bool {
        self.str_bytes(s) == self.str_bytes(t)
    }

    /// 47: only the one-character strings and the empty string are made here;
    /// the texts of the program are literals and do not need the pool.
    pub fn get_strings_started(&mut self) -> bool {
        self.pool_ptr = 0;
        self.str_ptr = 0;
        self.str_start.ensure(0);
        self.str_start.set(0, 0);
        // 48
        for k in 0..256 {
            if self.cannot_be_printed(k) {
                self.append_char(i32::from(b'^'));
                self.append_char(i32::from(b'^'));
                if k < 0o100 {
                    self.append_char(k + 0o100);
                } else if k < 0o200 {
                    self.append_char(k - 0o100);
                } else {
                    self.append_char(i32::from(HEX_DIGITS[(k / 16) as usize]));
                    self.append_char(i32::from(HEX_DIGITS[(k % 16) as usize]));
                }
            } else {
                self.append_char(k);
            }
            self.make_string();
        }
        let empty = self.make_string();
        debug_assert_eq!(empty, EMPTY_STRING);
        true
    }

    /// 49. The exceptions are those of the TeX Live table `cp227.tcx`.
    fn cannot_be_printed(&self, k: i32) -> bool {
        let (tab, vertical_tab) = (9, 11);
        let visible = i32::from(b' ')..=i32::from(b'~');
        if self.unicode {
            return !visible.contains(&k) && k < 0xA0;
        }
        let raw = self.config.eight_bit && (k > INVALID_CODE || (tab..=vertical_tab).contains(&k));
        !visible.contains(&k) && !raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(eight_bit: bool) -> Box<Engine> {
        let config = Config {
            eight_bit,
            ..Config::default()
        };
        let mut e = Engine::blank(config, None);
        assert!(e.get_strings_started());
        e
    }

    #[test]
    fn first_strings_show_characters_visibly() {
        let e = engine(false);
        assert_eq!(e.str_bytes(65), b"A");
        assert_eq!(e.str_bytes(13), b"^^M");
        assert_eq!(e.str_bytes(127), b"^^?");
        assert_eq!(e.str_bytes(0xE9), b"^^e9");
        assert_eq!(e.str_bytes(EMPTY_STRING), b"");
        assert_eq!(e.str_ptr, 257);

        let e = engine(true);
        assert_eq!(e.str_bytes(0xE9), [0xE9]);
        assert_eq!(e.str_bytes(127), b"^^?");
        // Of the control characters, the formats of TeX Live print these three.
        assert_eq!(e.str_bytes(9), b"\t");
        assert_eq!(e.str_bytes(13), b"^^M");

        let config = Config {
            program: Program::XeTex,
            ..Config::default()
        };
        let mut e = Engine::blank(config, None);
        assert!(e.get_strings_started());
        assert_eq!(e.str_bytes(9), b"^^I");
        assert_eq!(e.str_bytes(0x9F), b"^^9f");
        assert_eq!(e.str_bytes(0xE9), "é".as_bytes());
    }

    #[test]
    fn strings_are_compared_with_strings_and_buffer() {
        let mut e = engine(false);
        let mut add = |text: &[u8]| {
            text.iter().for_each(|&c| e.append_char(i32::from(c)));
            e.make_string()
        };
        let (a, b, c) = (add(b"hbox"), add(b"hbox"), add(b"hboxes"));
        assert!(e.str_eq_str(a, b));
        assert!(!e.str_eq_str(a, c));
        e.buffer[..7].copy_from_slice(b"\\hbox x");
        assert!(e.str_eq_buf(a, 1));
        assert!(!e.str_eq_buf(a, 0));
        e.flush_string();
        assert_eq!((e.str_ptr, e.cur_length()), (c, 0));
    }
}
