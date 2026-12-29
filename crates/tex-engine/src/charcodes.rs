//! The codes of the characters that the table of equivalents has no room for.
//!
//! `eqtb` keeps the category and the other codes of the characters 0 to 255, as in
//! the book. The entries of all further characters follow behind its last index, a
//! range for every kind of code. Only pages that were written take memory.

use std::sync::Arc;

use crate::constants::*;
use crate::state::*;

/// The kinds of codes, in the order of their ranges.
pub const CODE_KINDS: usize = 7;
const CAT: usize = 0;
const LC: usize = 1;
const UC: usize = 2;
const SF: usize = 3;
const MATH: usize = 4;
const DEL: usize = 5;
/// `\XeTeXcharclass`: this range serves the characters below 256 as well.
const CLASS: usize = 6;

const PAGE_BITS: i32 = 9;
const PAGE_SIZE: usize = 1 << PAGE_BITS;
const PAGES: usize = (NO_CHAR >> PAGE_BITS) as usize;

pub type CodePage = [EqEntry; PAGE_SIZE];
/// Empty as long as all codes have their initial value.
type Pages = Arc<Vec<Option<Arc<CodePage>>>>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CharCodes {
    kinds: [Pages; CODE_KINDS],
    #[cfg(feature = "luatex")]
    pub(crate) cat_tables: crate::luatex::catcodes::CatTables,
    #[cfg(feature = "luatex")]
    pub(crate) attributes: crate::luatex::attributes::Attributes,
    /// Sorted inter-character token registers followed by extended math fonts.
    pub(crate) sparse: Arc<Vec<(Ptr, EqEntry)>>,
}

/// The place of the code of character `c` in the table that starts at `base`.
#[inline(always)]
pub fn code_place(base: Ptr, c: i32) -> Ptr {
    if c < 256 && base <= EQTB_SIZE {
        return base + c;
    }
    let kind = match base {
        CAT_CODE_BASE => CAT,
        LC_CODE_BASE => LC,
        UC_CODE_BASE => UC,
        SF_CODE_BASE => SF,
        MATH_CODE_BASE => MATH,
        DEL_CODE_BASE => DEL,
        _ => CLASS,
    };
    place(kind, c)
}

/// The start of the table of character classes.
pub const CLASS_BASE: Ptr = place(CLASS, 0);

/// XeTeX reserves 4095 for boundaries and skips class 4096.
/// Its scanner also accepts 4096 on either side of a pair.
pub const BOUNDARY_CLASS: i32 = 4095;
pub const IGNORED_CLASS: i32 = BOUNDARY_CLASS + 1;
pub const INTER_CHAR_BASE: Ptr = place(CODE_KINDS, 0);
pub const INTER_CHAR_END: Ptr = transition_place(IGNORED_CLASS, IGNORED_CLASS);

// The classic tables have 16 entries per style. Place only the remaining
// 240 per style after the last possible inter-character token register.
pub const FAMILY_BASE: Ptr = INTER_CHAR_END + 1;
pub const FAMILY_END: Ptr = FAMILY_BASE + 3 * 240 - 1;

#[inline]
pub const fn family_place(size: i32, family: i32) -> Ptr {
    if family < 16 {
        MATH_FONT_BASE + size + family
    } else {
        FAMILY_BASE + (size / 16) * 240 + family - 16
    }
}

pub const fn transition_place(left: i32, right: i32) -> Ptr {
    INTER_CHAR_BASE + left * IGNORED_CLASS + right
}

const fn place(kind: usize, c: i32) -> Ptr {
    EQTB_SIZE + 1 + kind as i32 * NO_CHAR + c
}

/// The name of the primitive for the code at `p`, and the character.
pub fn code_of_place(p: Ptr) -> (&'static str, i32) {
    const NAMES: [&str; CODE_KINDS] = [
        "catcode",
        "lccode",
        "uccode",
        "sfcode",
        "mathcode",
        "delcode",
        "XeTeXcharclass",
    ];
    let (kind, c) = split(p);
    (NAMES[kind], c)
}

fn split(p: Ptr) -> (usize, i32) {
    let index = p - EQTB_SIZE - 1;
    ((index / NO_CHAR) as usize, index % NO_CHAR)
}

/// The code that a character has at the start of INITEX.
fn initial_code(kind: usize, c: i32) -> i32 {
    match kind {
        CAT => OTHER_CHAR,
        SF => 1000,
        MATH => c,
        DEL => -1,
        _ => 0,
    }
}

fn initial_entry(kind: usize, c: i32) -> EqEntry {
    EqEntry {
        kind: DATA as u16,
        level: LEVEL_ONE as u16,
        equiv: initial_code(kind, c),
    }
}

impl CharCodes {
    fn page(&self, kind: usize, c: i32) -> Option<&CodePage> {
        let page = self.kinds[kind].get((c >> PAGE_BITS) as usize)?;
        page.as_deref()
    }

    fn entry(&self, kind: usize, c: i32) -> EqEntry {
        match self.page(kind, c) {
            Some(page) => page[c as usize % PAGE_SIZE],
            None => initial_entry(kind, c),
        }
    }

    pub fn get(&self, p: Ptr) -> EqEntry {
        #[cfg(feature = "luatex")]
        if p >= crate::luatex::attributes::BASE {
            return self.attributes.get(p);
        }
        if p >= INTER_CHAR_BASE {
            return self
                .sparse
                .binary_search_by_key(&p, |&(k, _)| k)
                .map(|i| self.sparse[i].1)
                .unwrap_or(EqEntry {
                    kind: if p >= FAMILY_BASE { DATA } else { UNDEFINED_CS } as u16,
                    level: LEVEL_ONE as u16,
                    equiv: NULL,
                });
        }
        let (kind, c) = split(p);
        self.entry(kind, c)
    }

    pub fn set(&mut self, p: Ptr, entry: EqEntry) {
        #[cfg(feature = "luatex")]
        if p >= crate::luatex::attributes::BASE {
            self.attributes.set(p, entry);
            return;
        }
        if p >= INTER_CHAR_BASE {
            let entries = Arc::make_mut(&mut self.sparse);
            // Both NULL_FONT and NULL are zero. Keep local clears until unsave.
            let clear = entry.equiv == NULL && i32::from(entry.level) <= LEVEL_ONE;
            match entries.binary_search_by_key(&p, |&(k, _)| k) {
                Ok(i) if clear => {
                    entries.remove(i);
                }
                Ok(i) => entries[i].1 = entry,
                Err(i) if !clear => entries.insert(i, (p, entry)),
                Err(_) => {}
            }
            return;
        }
        let (kind, c) = split(p);
        let pages = Arc::make_mut(&mut self.kinds[kind]);
        if pages.is_empty() {
            pages.resize(PAGES, None);
        }
        let first = c & !(PAGE_SIZE as i32 - 1);
        let page = pages[(c >> PAGE_BITS) as usize].get_or_insert_with(|| {
            Arc::new(std::array::from_fn(|k| {
                initial_entry(kind, first + k as i32)
            }))
        });
        Arc::make_mut(page)[c as usize % PAGE_SIZE] = entry;
    }

    /// All codes that are not the initial ones, as runs of neighbours with the same
    /// `run_value`: place of the first, length and this value.
    pub fn runs(&self) -> Vec<(Ptr, i32, i32)> {
        let mut runs: Vec<(Ptr, i32, i32)> = Vec::new();
        for (kind, pages) in self.kinds.iter().enumerate() {
            for (number, page) in pages.iter().enumerate() {
                for (k, entry) in page.iter().flat_map(|page| page.iter().enumerate()) {
                    let c = (number * PAGE_SIZE + k) as i32;
                    if entry.equiv == initial_code(kind, c) {
                        continue;
                    }
                    let value = run_value(kind, c, entry.equiv);
                    let p = place(kind, c);
                    match runs.last_mut() {
                        Some((first, length, same)) if *first + *length == p && *same == value => {
                            *length += 1;
                        }
                        _ => runs.push((p, 1, value)),
                    }
                }
            }
        }
        runs
    }

    /// Sets the codes of a run from `runs`. False if there is no such place.
    pub fn set_run(&mut self, (first, length, value): (Ptr, i32, i32)) -> bool {
        let places = first..first.saturating_add(length);
        if places.start <= EQTB_SIZE || places.end > place(CODE_KINDS, 0) {
            return false;
        }
        for p in places {
            let (kind, c) = split(p);
            let equiv = match kind {
                LC | UC | MATH => value.wrapping_add(c),
                _ => value,
            };
            self.set(
                p,
                EqEntry {
                    equiv,
                    ..initial_entry(kind, c)
                },
            );
        }
        true
    }

    /// The places whose entries are not the same in both tables.
    pub fn differences<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = Ptr> + 'a {
        let kinds = std::iter::zip(&self.kinds, &other.kinds).enumerate();
        kinds
            .filter(|(_, (a, b))| !Arc::ptr_eq(a, b))
            .flat_map(|(kind, (a, b))| (0..a.len().max(b.len())).map(move |n| (kind, a, b, n)))
            .filter(|(_, a, b, n)| {
                match (
                    a.get(*n).and_then(Option::as_ref),
                    b.get(*n).and_then(Option::as_ref),
                ) {
                    (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                    (a, b) => a.is_some() || b.is_some(),
                }
            })
            .flat_map(|(kind, _, _, n)| {
                (0..PAGE_SIZE).map(move |k| place(kind, (n * PAGE_SIZE + k) as i32))
            })
            .filter(|&p| self.get(p) != other.get(p))
    }
}

/// The codes of neighbours are often neighbours themselves. For such kinds this is the
/// distance of the code from the character.
fn run_value(kind: usize, c: i32, code: i32) -> i32 {
    match kind {
        LC | UC | MATH => code.wrapping_sub(c),
        _ => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_kept_in_runs() {
        let mut codes = CharCodes::default();
        let place = |base, c| code_place(base, c);
        assert_eq!(place(CAT_CODE_BASE, 255), CAT_CODE_BASE + 255);
        assert_eq!(codes.get(place(CAT_CODE_BASE, 256)).equiv, OTHER_CHAR);
        assert_eq!(codes.get(place(DEL_CODE_BASE, MAX_CHAR)).equiv, -1);
        assert!(codes.runs().is_empty());
        let mut set = |base, c, equiv| {
            let old = codes.get(place(base, c));
            codes.set(place(base, c), EqEntry { equiv, ..old });
        };
        for c in 0x4E00..0x9FFF {
            set(CAT_CODE_BASE, c, LETTER);
            set(LC_CODE_BASE, c, c);
        }
        set(SF_CODE_BASE, 300, 999);
        set(CLASS_BASE, 65, 4095);
        let han = 0x9FFF - 0x4E00;
        let runs = [
            (place(CAT_CODE_BASE, 0x4E00), han, LETTER),
            (place(LC_CODE_BASE, 0x4E00), han, 0),
            (place(SF_CODE_BASE, 300), 1, 999),
            (CLASS_BASE + 65, 1, 4095),
        ];
        assert_eq!(codes.runs(), runs);
        let mut copy = CharCodes::default();
        assert!(runs.into_iter().all(|run| copy.set_run(run)));
        assert_eq!(copy, codes);
        assert!(!copy.set_run((CLASS_BASE + MAX_CHAR, 2, 0)));
        assert!(!copy.set_run((EQTB_SIZE, 1, 0)));
        assert_eq!(code_of_place(CLASS_BASE + 65), ("XeTeXcharclass", 65));

        copy.set(place(UC_CODE_BASE, 257), EqEntry::default());
        let differences: Vec<Ptr> = copy.differences(&codes).collect();
        assert_eq!(differences, [place(UC_CODE_BASE, 257)]);
    }
}
