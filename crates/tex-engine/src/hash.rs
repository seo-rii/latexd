//! The table of control sequence names (part 18).
//!
//! The book uses coalescing lists inside the table itself. Here a separate
//! array of buckets holds the first member of each chain, and new names take
//! positions in increasing order, so the used part of the table is compact.

use crate::constants::*;
use crate::encoding::{decode, push};
use crate::state::*;

/// The first byte of the name of an active character. No other name has it.
const ACTIVE_MARK: u8 = 0xFF;
/// From here on, a character does not fit in 16 bits.
const WIDE_CHAR: i32 = 0x10000;

/// A control sequence that belongs to one character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsCharacter {
    /// An active character.
    Active(i32),
    /// A name of one character.
    Single(i32),
}

/// 261: the bucket of a name (FNV-1a, folded).
fn bucket_of(name: &[u8]) -> i32 {
    let mut h: u32 = 0x811C_9DC5;
    for &c in name {
        h = (h ^ u32::from(c)).wrapping_mul(0x0100_0193);
    }
    ((h ^ (h >> 16)) % HASH_BUCKETS as u32) as i32
}

impl Engine {
    /// 259
    pub fn id_lookup(&mut self, j: i32, l: i32) -> i32 {
        let range = j as usize..(j + l) as usize;
        let name = &self.buffer[range.clone()];
        let h = bucket_of(name);
        if let Some(p) = self.find_name(h, name) {
            return p;
        }
        if self.no_new_control_sequence {
            return UNDEFINED_CONTROL_SEQUENCE;
        }
        let name = self.buffer[range].to_vec();
        self.insert_name(h, &name)
    }

    fn find_name(&self, h: i32, name: &[u8]) -> Option<Ptr> {
        let mut p = self.hash_bucket.get(h);
        while p != 0 {
            if self.str_bytes(self.cs_text(p)) == name {
                return Some(p);
            }
            p = self.cs_next(p);
        }
        None
    }

    /// 260. A full table (more than half a million names) makes the new name
    /// undefined, because this function cannot report an error.
    fn insert_name(&mut self, h: i32, name: &[u8]) -> Ptr {
        let p = self.hash_used;
        if p >= FROZEN_CONTROL_SEQUENCE {
            return UNDEFINED_CONTROL_SEQUENCE;
        }
        // Move the string under construction up to make room for another.
        let l = name.len() as i32;
        let start = self.str_start.get(self.str_ptr);
        let d = self.pool_ptr - start;
        if d > 0 {
            self.str_pool.ensure(self.pool_ptr + l);
            for k in (start..self.pool_ptr).rev() {
                self.str_pool.set(k + l, self.str_pool.get(k));
            }
            self.pool_ptr = start;
        }
        for &c in name {
            self.append_byte(c);
        }
        let text = self.make_string();
        self.pool_ptr += d;
        self.hash_used += 1;
        self.cs_count += 1;
        self.link_name(p, h, text);
        p
    }

    /// The control sequence with the name `c`.
    pub fn single_control_sequence(&mut self, c: i32) -> Ptr {
        if c < 256 {
            return SINGLE_BASE + c;
        }
        let mut name = Vec::with_capacity(4);
        push(c, &mut name);
        self.character_name(&name, c >= WIDE_CHAR)
    }

    /// The place of the active character `c`.
    pub fn active_control_sequence(&mut self, c: i32) -> Ptr {
        if c < 256 {
            return ACTIVE_BASE + c;
        }
        let mut name = vec![ACTIVE_MARK];
        push(c, &mut name);
        self.character_name(&name, false)
    }

    /// The table of equivalents has places for 256 characters; the others have a name
    /// in the hash table, which is made whenever it is missing.
    fn character_name(&mut self, name: &[u8], counted: bool) -> Ptr {
        let h = bucket_of(name);
        self.find_name(h, name).unwrap_or_else(|| {
            let cs_count = self.cs_count;
            let p = self.insert_name(h, name);
            if !counted {
                self.cs_count = cs_count;
            }
            p
        })
    }

    /// What `p` stands for, if it is not a name of several characters.
    pub fn character_of(&self, p: Ptr) -> Option<CsCharacter> {
        match p {
            ACTIVE_BASE..SINGLE_BASE => Some(CsCharacter::Active(p - ACTIVE_BASE)),
            SINGLE_BASE..NULL_CS => Some(CsCharacter::Single(p - SINGLE_BASE)),
            NULL_CS => None,
            HASH_BASE..FROZEN_CONTROL_SEQUENCE if self.unicode => {
                let name = self.str_bytes(self.cs_text(p));
                if let [ACTIVE_MARK, name @ ..] = name {
                    return Some(CsCharacter::Active(decode(name).0));
                }
                let (c, length) = decode(name);
                // XeTeX treats these like longer names.
                (length == name.len() && c < WIDE_CHAR).then_some(CsCharacter::Single(c))
            }
            _ => None,
        }
    }

    /// Puts the control sequence at `p` in front of the chain of bucket `h`.
    fn link_name(&mut self, p: Ptr, h: i32, text: i32) {
        let next = self.hash_bucket.get(h);
        self.hash.set(p, HashEntry { next, text });
        self.hash_bucket.set(h, p);
    }

    /// Enters the names of a loaded format, given as string numbers in table
    /// order, into the empty table. The chains get the order they had before.
    pub(crate) fn rebuild_hash(&mut self, texts: &[i32]) {
        for &text in texts {
            let h = bucket_of(self.str_bytes(text));
            let p = self.hash_used;
            self.hash_used += 1;
            self.link_name(p, h, text);
        }
    }

    /// The character for which the control sequence `p` stands when it is active.
    pub fn active_character(&self, p: Ptr) -> Option<i32> {
        match self.character_of(p) {
            Some(CsCharacter::Active(c)) => Some(c),
            _ => None,
        }
    }

    /// 262
    pub fn print_cs(&mut self, p: i32) {
        let space = i32::from(b' ');
        if p < HASH_BASE {
            if p >= SINGLE_BASE {
                if p == NULL_CS {
                    self.print_esc("csname");
                    self.print_esc("endcsname");
                    self.print_char(space);
                } else {
                    self.print_esc_num(p - SINGLE_BASE);
                    if self.cat_code(p - SINGLE_BASE) == LETTER {
                        self.print_char(space);
                    }
                }
            } else if p < ACTIVE_BASE {
                self.print_esc("IMPOSSIBLE.");
            } else {
                self.print(p - ACTIVE_BASE);
            }
        } else if p >= UNDEFINED_CONTROL_SEQUENCE {
            self.print_esc("IMPOSSIBLE.");
        } else {
            let text = self.cs_text(p);
            if text < 0 || text >= self.str_ptr {
                self.print_esc("NONEXISTENT.");
                return;
            }
            let character = if self.unicode {
                self.character_of(p)
            } else {
                None
            };
            if let Some(CsCharacter::Active(c)) = character {
                self.print_character(c);
                return;
            }
            self.print_esc_num(text);
            let visible_end = match character {
                Some(CsCharacter::Single(c)) => self.cat_code(c) != LETTER,
                _ => false,
            };
            if !visible_end {
                self.print_char(space);
            }
        }
    }

    /// 263
    pub fn sprint_cs(&mut self, p: i32) {
        if p < HASH_BASE {
            if p < SINGLE_BASE {
                self.print(p - ACTIVE_BASE);
            } else if p < NULL_CS {
                self.print_esc_num(p - SINGLE_BASE);
            } else {
                self.print_esc("csname");
                self.print_esc("endcsname");
            }
        } else if self.unicode
            && let Some(CsCharacter::Active(c)) = self.character_of(p)
        {
            self.print_character(c);
        } else {
            self.print_esc_num(self.cs_text(p));
        }
    }

    #[cfg(feature = "luatex")]
    pub(crate) fn lua_find_control_sequence(&self, name: &[u8]) -> Option<Ptr> {
        match name {
            [] => Some(NULL_CS),
            [single] if single.is_ascii() => Some(SINGLE_BASE + i32::from(*single)),
            _ => self.find_name(bucket_of(name), name),
        }
    }

    /// The control sequence for a name supplied by Lua.
    #[cfg(feature = "luatex")]
    pub(crate) fn lua_control_sequence(&mut self, name: &[u8]) -> Ptr {
        if let [byte] = name {
            return i32::from(*byte) + SINGLE_BASE;
        }
        let h = bucket_of(name);
        self.find_name(h, name)
            .unwrap_or_else(|| self.insert_name(h, name))
    }

    /// 264
    pub fn primitive(&mut self, s: &str, c: i32, o: i32) {
        let name = s.as_bytes();
        self.cur_val = if let [single] = name {
            i32::from(*single) + SINGLE_BASE
        } else {
            let h = bucket_of(name);
            match self.find_name(h, name) {
                Some(p) => p,
                None => self.insert_name(h, name),
            }
        };
        self.eqtb.set(
            self.cur_val,
            EqEntry {
                kind: c as u16,
                level: LEVEL_ONE as u16,
                equiv: o,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::charcodes::code_place;

    /// An engine with the 256 one-character strings and an empty hash table.
    fn engine() -> Box<Engine> {
        let mut e = Engine::blank(Config::default(), None);
        for c in 0..256 {
            e.append_char(c);
            e.str_ptr += 1;
            e.str_start.ensure(e.str_ptr);
            e.str_start.set(e.str_ptr, e.pool_ptr);
        }
        e.hash_used = HASH_BASE;
        e
    }

    #[test]
    fn characters_above_255_have_names_of_their_own() {
        let config = Config {
            program: Program::XeTex,
            ..Config::default()
        };
        let mut e = Engine::blank(config, None);
        e.get_strings_started();
        e.hash_used = HASH_BASE;
        e.set_int_par(NEW_LINE_CHAR_CODE, -1);
        e.set_int_par(ESCAPE_CHAR_CODE, i32::from(b'\\'));
        e.no_new_control_sequence = true;
        assert_eq!(e.active_control_sequence(0xE9), ACTIVE_BASE + 0xE9);
        assert_eq!(e.single_control_sequence(0xE9), SINGLE_BASE + 0xE9);
        let (active, single) = (
            e.active_control_sequence(256),
            e.single_control_sequence(256),
        );
        assert_ne!(active, single);
        assert_eq!(e.active_control_sequence(256), active);
        assert_eq!(e.active_character(active), Some(256));
        assert_eq!(e.character_of(single), Some(CsCharacter::Single(256)));
        assert_eq!(e.cs_count, 0);
        let wide = e.single_control_sequence(0x1F600);
        assert_eq!((e.character_of(wide), e.cs_count), (None, 1));
        e.selector = NEW_STRING;
        for p in [active, single, wide] {
            e.print_cs(p);
        }
        e.char_codes.set(
            code_place(CAT_CODE_BASE, 256),
            EqEntry {
                equiv: LETTER,
                ..EqEntry::default()
            },
        );
        e.print_cs(single);
        e.sprint_cs(active);
        let s = e.make_string();
        assert_eq!(e.str_text(s), "Ā\\Ā\\\u{1F600} \\Ā Ā");
    }

    #[test]
    fn unknown_names_are_only_entered_when_allowed() {
        let mut e = engine();
        e.no_new_control_sequence = true;
        e.buffer[..6].copy_from_slice(b"\\hbox ");
        assert_eq!(e.id_lookup(1, 4), UNDEFINED_CONTROL_SEQUENCE);
        assert_eq!((e.hash_used, e.cs_count), (HASH_BASE, 0));
        // An empty chain and a name of another length do not match.
        assert_eq!(e.find_name(bucket_of(b"hbo"), b"hbo"), None);
    }
}
