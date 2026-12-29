//! LuaTeX's integer attribute registers. These live above the normal
//! equivalents, so the save stack can restore them like a count register
//! without changing the layout of the byte and XeTeX profiles.

use std::{collections::BTreeMap, sync::Arc};

use crate::constants::*;
use crate::state::*;

pub(crate) const REGISTER_CODE: i32 = 213;
pub(crate) const DEF_CODE: i32 = 214;
pub(crate) const BASE: Ptr = crate::charcodes::FAMILY_END + 1;
pub(crate) const MAX_NUMBER: i32 = 65535;

pub(crate) fn entry(value: i32) -> EqEntry {
    EqEntry {
        kind: DATA as u16,
        level: LEVEL_ONE as u16,
        equiv: value,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Attributes(pub(crate) Arc<BTreeMap<Ptr, EqEntry>>);

impl Attributes {
    pub(crate) fn get(&self, place: Ptr) -> EqEntry {
        self.0
            .get(&place)
            .copied()
            .unwrap_or_else(|| entry(-INFINITY))
    }

    pub(crate) fn set(&mut self, place: Ptr, value: EqEntry) {
        let values = Arc::make_mut(&mut self.0);
        if value == entry(-INFINITY) {
            values.remove(&place);
        } else {
            values.insert(place, value);
        }
    }
}

impl Engine {
    pub(crate) fn scan_attribute_place(&mut self) -> R<Ptr> {
        self.scan_bounded_int(
            MAX_NUMBER,
            "Bad register code",
            "An attribute register number must be between 0 and 65535.",
        )?;
        Ok(BASE + self.cur_val)
    }
}
