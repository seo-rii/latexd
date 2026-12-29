//! The table of control sequence names (part 18).
//!
//! The book uses coalescing lists inside the table itself. Here a separate
//! array of buckets holds the first member of each chain, and new names take
//! positions in increasing order, so the used part of the table is compact.

use crate::constants::*;
use crate::state::*;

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
            self.append_char(i32::from(c));
        }
        let text = self.make_string();
        self.pool_ptr += d;
        self.hash_used += 1;
        self.cs_count += 1;
        self.link_name(p, h, text);
        p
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
        (ACTIVE_BASE..SINGLE_BASE)
            .contains(&p)
            .then_some(p - ACTIVE_BASE)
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
            } else {
                self.print_esc_num(text);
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
        } else {
            self.print_esc_num(self.cs_text(p));
        }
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
