//! LuaTeX keeps independent category codes for each numbered table. A save
//! copies the visible values, even those local to the current TeX group.
//! Group exits undo writes on the table selected at the time of the write.

use std::{collections::BTreeMap, sync::Arc};

use crate::constants::*;
use crate::state::*;

// The profiles have disjoint primitive sets. Reuse a XeTeX-only slot so
// existing pdfTeX and XeTeX formats have the same table layout.
pub(crate) const SELECT: Ptr = INT_BASE + XETEX_UPWARDS_MODE_CODE;
pub(crate) const INIT: i32 = 211;
pub(crate) const SAVE: i32 = 212;

pub(crate) const PAGE: i32 = 256;
type Pages = Arc<BTreeMap<i32, Arc<[u8; PAGE as usize]>>>;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CatTables {
    // Table zero exists implicitly even before its first assignment.
    pub(crate) tables: BTreeMap<i32, Pages>,
    saved: BTreeMap<(i32, i32, i32), u8>,
}

fn initial(c: i32) -> i32 {
    match c {
        0 | 0xfeff => IGNORE,
        13 => CAR_RET,
        32 => SPACER,
        37 => COMMENT,
        65..=90 | 97..=122 => LETTER,
        92 => ESCAPE,
        127 => INVALID_CHAR,
        _ => OTHER_CHAR,
    }
}

impl CatTables {
    fn put(&mut self, table: i32, c: i32, code: u8) {
        let pages = self.tables.entry(table).or_default();
        let number = c / PAGE;
        let page = Arc::make_mut(pages).entry(number).or_insert_with(|| {
            Arc::new(std::array::from_fn(|i| {
                initial(number * PAGE + i as i32) as u8
            }))
        });
        Arc::make_mut(page)[(c % PAGE) as usize] = code;
    }

    pub(crate) fn restore(&mut self, level: i32) {
        while let Some((&(saved_level, table, c), &code)) = self.saved.last_key_value() {
            if saved_level <= level {
                break;
            }
            self.saved.pop_last();
            self.put(table, c, code);
        }
    }

    pub(crate) fn known(&self, table: i32) -> bool {
        table == 0 || self.tables.contains_key(&table)
    }
}

impl Engine {
    pub(crate) fn lua_cat_code(&self, table: i32, c: i32) -> Option<i32> {
        let pages = self.char_codes.cat_tables.tables.get(&table);
        if (table != 0 && pages.is_none()) || !(0..=MAX_CHAR).contains(&c) {
            return None;
        }
        Some(match pages.and_then(|p| p.get(&(c / PAGE))) {
            Some(page) => i32::from(page[(c % PAGE) as usize]),
            None => initial(c),
        })
    }

    pub(crate) fn lua_set_cat_code(&mut self, table: i32, c: i32, code: i32, global: bool) {
        let Some(old) = self.lua_cat_code(table, c) else {
            return;
        };
        if !(0..=MAX_CHAR_CODE).contains(&code) {
            return;
        }
        let cats = &mut self.char_codes.cat_tables;
        if global {
            for level in LEVEL_ONE + 1..=self.cur_level {
                cats.saved.remove(&(level, table, c));
            }
        } else if self.cur_level > LEVEL_ONE {
            cats.saved
                .entry((self.cur_level, table, c))
                .or_insert(old as u8);
        }
        if old != code {
            cats.put(table, c, code as u8);
        }
    }

    pub(crate) fn invalid_cat_table(&mut self) -> R {
        self.print_err("Invalid \\catcode table");
        self.help(&["Use an initialized category code table numbered 0 to 32767."]);
        self.error()
    }

    pub(crate) fn make_cat_table(&mut self, copy: bool) -> R {
        self.scan_int()?;
        let target = self.cur_val;
        let current = self.equiv(SELECT);
        if !(0..MAX_REGISTERS).contains(&target) || target == current {
            return self.invalid_cat_table();
        }
        let cats = &mut self.char_codes.cat_tables;
        let pages = if copy {
            cats.tables.get(&current).cloned().unwrap_or_default()
        } else {
            Pages::default()
        };
        cats.saved.retain(|&(_, table, _), _| table != target);
        cats.tables.insert(target, pages);
        Ok(())
    }
}
