//! The table of equivalents: names of parameters, display of entries, grouping
//! and restoring (parts 17 and 19).

use crate::charcodes::code_of_place;
use crate::constants::*;
use crate::extcodes::extended_name;
use crate::state::*;

/// Names of the glue parameters in the order of their codes (224).
pub(crate) const GLUE_PAR_NAMES: [&str; 18] = [
    "lineskip",
    "baselineskip",
    "parskip",
    "abovedisplayskip",
    "belowdisplayskip",
    "abovedisplayshortskip",
    "belowdisplayshortskip",
    "leftskip",
    "rightskip",
    "topskip",
    "splittopskip",
    "tabskip",
    "spaceskip",
    "xspaceskip",
    "parfillskip",
    "thinmuskip",
    "medmuskip",
    "thickmuskip",
];

/// Names of the integer parameters in the order of their codes (236).
pub(crate) const INT_PAR_NAMES: [&str; 55] = [
    "pretolerance",
    "tolerance",
    "linepenalty",
    "hyphenpenalty",
    "exhyphenpenalty",
    "clubpenalty",
    "widowpenalty",
    "displaywidowpenalty",
    "brokenpenalty",
    "binoppenalty",
    "relpenalty",
    "predisplaypenalty",
    "postdisplaypenalty",
    "interlinepenalty",
    "doublehyphendemerits",
    "finalhyphendemerits",
    "adjdemerits",
    "mag",
    "delimiterfactor",
    "looseness",
    "time",
    "day",
    "month",
    "year",
    "showboxbreadth",
    "showboxdepth",
    "hbadness",
    "vbadness",
    "pausing",
    "tracingonline",
    "tracingmacros",
    "tracingstats",
    "tracingparagraphs",
    "tracingpages",
    "tracingoutput",
    "tracinglostchars",
    "tracingcommands",
    "tracingrestores",
    "uchyph",
    "outputpenalty",
    "maxdeadcycles",
    "hangafter",
    "floatingpenalty",
    "globaldefs",
    "fam",
    "escapechar",
    "defaulthyphenchar",
    "defaultskewchar",
    "endlinechar",
    "newlinechar",
    "language",
    "lefthyphenmin",
    "righthyphenmin",
    "holdinginserts",
    "errorcontextlines",
];

/// Names of the dimension parameters in the order of their codes (247).
pub(crate) const DIMEN_PAR_NAMES: [&str; 21] = [
    "parindent",
    "mathsurround",
    "lineskiplimit",
    "hsize",
    "vsize",
    "maxdepth",
    "splitmaxdepth",
    "boxmaxdepth",
    "hfuzz",
    "vfuzz",
    "delimitershortfall",
    "nulldelimiterspace",
    "scriptspace",
    "predisplaysize",
    "displaywidth",
    "displayindent",
    "overfullrule",
    "hangindent",
    "hoffset",
    "voffset",
    "emergencystretch",
];

/// Year, month and day of a day number counted from 1970-01-01 (Gregorian
/// calendar, valid for negative numbers as well).
pub(crate) fn civil_date(days: i64) -> (i32, i32, i32) {
    // Count from 0000-03-01, so that a leap day ends its year.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year as i32, month as i32, day as i32)
}

impl Engine {
    /// 225
    pub fn print_skip_param(&mut self, n: i32) {
        match GLUE_PAR_NAMES.get(n as usize) {
            Some(name) => self.print_esc(name),
            None if n == XETEX_LINEBREAK_SKIP_CODE => self.print_esc("XeTeXlinebreakskip"),
            None => self.print_s("[unknown glue parameter!]"),
        }
    }

    /// 237
    pub fn print_param(&mut self, n: i32) {
        match INT_PAR_NAMES.get(n as usize) {
            Some(name) => self.print_esc(name),
            None => match extended_name(self.config.program, ASSIGN_INT, INT_BASE + n) {
                Some(name) => self.print_esc(name),
                None => self.print_s("[unknown integer parameter!]"),
            },
        }
    }

    /// 241. The clock is `config.epoch_seconds` (UTC); 0 stands for the date
    /// that the book uses.
    pub fn fix_date_and_time(&mut self) {
        let seconds = self.config.epoch_seconds;
        if seconds == 0 {
            self.sys_time = 12 * 60;
            (self.sys_year, self.sys_month, self.sys_day) = (1776, 7, 4);
        } else {
            self.sys_time = (seconds.rem_euclid(86_400) / 60) as i32;
            (self.sys_year, self.sys_month, self.sys_day) = civil_date(seconds.div_euclid(86_400));
        }
        self.set_int_par(TIME_CODE, self.sys_time);
        self.set_int_par(DAY_CODE, self.sys_day);
        self.set_int_par(MONTH_CODE, self.sys_month);
        self.set_int_par(YEAR_CODE, self.sys_year);
    }

    /// Something in the transcript is worth reading.
    pub(crate) fn note_warning(&mut self) {
        self.history = self.history.max(WARNING_ISSUED);
        self.warnings += 1;
    }

    /// 245
    pub fn begin_diagnostic(&mut self) {
        self.old_setting = self.selector;
        if self.tracing_online() <= 0 && self.selector == TERM_AND_LOG {
            self.selector -= 1;
            self.note_warning();
        }
    }

    /// 245
    pub fn end_diagnostic(&mut self, blank_line: bool) {
        self.print_nl("");
        if blank_line {
            self.print_ln();
        }
        self.selector = self.old_setting;
    }

    /// 247
    pub fn print_length_param(&mut self, n: i32) {
        match DIMEN_PAR_NAMES.get(n as usize) {
            Some(name) => self.print_esc(name),
            None => match extended_name(self.config.program, ASSIGN_DIMEN, DIMEN_BASE + n) {
                Some(name) => self.print_esc(name),
                None => self.print_s("[unknown dimen parameter!]"),
            },
        }
    }

    /// 252
    pub fn show_eqtb(&mut self, n: i32) {
        if n < ACTIVE_BASE {
            self.print_char(i32::from(b'?'));
        } else if n < GLUE_BASE {
            // 223
            self.sprint_cs(n);
            self.print_equals();
            self.print_cmd_chr(self.eq_type(n), self.equiv(n));
            if self.eq_type(n) >= CALL {
                self.print_char(i32::from(b':'));
                self.show_token_list(self.link(self.equiv(n)), NULL, 32);
            }
        } else if n < LOCAL_BASE {
            self.show_glue_entry(n);
        } else if n < INT_BASE {
            self.show_local_entry(n);
        } else if n < DIMEN_BASE {
            // 242
            if n < COUNT_BASE {
                self.print_param(n - INT_BASE);
            } else if n < DEL_CODE_BASE {
                self.print_register("count", n - COUNT_BASE);
            } else {
                self.print_register("delcode", n - DEL_CODE_BASE);
            }
            self.print_equals();
            self.print_int(self.equiv(n));
        } else if n <= EQTB_SIZE {
            // 251
            if n < SCALED_BASE {
                self.print_length_param(n - DIMEN_BASE);
            } else {
                self.print_register("dimen", n - SCALED_BASE);
            }
            self.print_equals();
            self.print_scaled(self.equiv(n));
            self.print_s("pt");
        } else {
            #[cfg(feature = "luatex")]
            if n >= crate::luatex::attributes::BASE {
                self.print_register("attribute", n - crate::luatex::attributes::BASE);
                self.print_equals();
                self.print_int(self.register_value(n));
                return;
            }
            if n >= crate::charcodes::FAMILY_BASE {
                let slot = n - crate::charcodes::FAMILY_BASE;
                self.print_size((slot / 240) * 16);
                self.print_int(slot % 240 + 16);
                self.print_equals();
                self.print_esc_num(self.font_id_text(self.entry(n).equiv));
                return;
            }
            if n >= crate::charcodes::INTER_CHAR_BASE {
                self.print_s("?=?");
                return;
            }
            let (name, c) = code_of_place(n);
            self.print_register(name, c);
            self.print_equals();
            self.print_int(self.entry(n).equiv);
        }
    }

    fn print_equals(&mut self) {
        self.print_char(i32::from(b'='));
    }

    fn print_register(&mut self, name: &str, n: i32) {
        self.print_esc(name);
        self.print_int(n);
    }

    /// 229
    fn show_glue_entry(&mut self, n: i32) {
        if n < SKIP_BASE {
            self.print_skip_param(n - GLUE_BASE);
            self.print_equals();
            if !(THIN_MU_SKIP_CODE..=THICK_MU_SKIP_CODE).contains(&(n - GLUE_BASE)) {
                self.print_spec(self.equiv(n), "pt");
            } else {
                self.print_spec(self.equiv(n), "mu");
            }
        } else if n < MU_SKIP_BASE {
            self.print_register("skip", n - SKIP_BASE);
            self.print_equals();
            self.print_spec(self.equiv(n), "pt");
        } else {
            self.print_register("muskip", n - MU_SKIP_BASE);
            self.print_equals();
            self.print_spec(self.equiv(n), "mu");
        }
    }

    /// 233
    fn show_local_entry(&mut self, n: i32) {
        let equiv = self.equiv(n);
        if n == PAR_SHAPE_LOC {
            self.print_esc("parshape");
            self.print_equals();
            if equiv == NULL {
                self.print_char(i32::from(b'0'));
            } else {
                self.print_int(self.info(equiv));
            }
        } else if n < OUTPUT_ROUTINE_LOC {
            self.print_cmd_chr(SET_SHAPE, n);
            self.print_equals();
            self.show_penalty_array(equiv);
        } else if n < BOX_BASE {
            if n < TOKS_BASE {
                self.print_cmd_chr(ASSIGN_TOKS, n);
            } else {
                self.print_register("toks", n - TOKS_BASE);
            }
            self.print_equals();
            if equiv != NULL {
                self.show_token_list(self.link(equiv), NULL, 32);
            }
        } else if n < CUR_FONT_LOC {
            self.print_register("box", n - BOX_BASE);
            self.print_equals();
            if equiv == NULL {
                self.print_s("void");
            } else {
                self.depth_threshold = 0;
                self.breadth_max = 1;
                self.show_node_list(equiv);
            }
        } else if n < CAT_CODE_BASE {
            // 234
            if n == CUR_FONT_LOC {
                self.print_s("current font");
            } else if n < MATH_FONT_BASE + 16 {
                self.print_register("textfont", n - MATH_FONT_BASE);
            } else if n < MATH_FONT_BASE + 32 {
                self.print_register("scriptfont", n - MATH_FONT_BASE - 16);
            } else {
                self.print_register("scriptscriptfont", n - MATH_FONT_BASE - 32);
            }
            self.print_equals();
            self.print_esc_num(self.font_id_text(equiv));
        } else {
            // 235
            if n < LC_CODE_BASE {
                self.print_register("catcode", n - CAT_CODE_BASE);
            } else if n < UC_CODE_BASE {
                self.print_register("lccode", n - LC_CODE_BASE);
            } else if n < SF_CODE_BASE {
                self.print_register("uccode", n - UC_CODE_BASE);
            } else if n < MATH_CODE_BASE {
                self.print_register("sfcode", n - SF_CODE_BASE);
            } else {
                self.print_register("mathcode", n - MATH_CODE_BASE);
            }
            self.print_equals();
            self.print_int(equiv);
        }
    }

    /// 273, without the capacity check: the save stack grows.
    fn note_save_ptr(&mut self) {
        if self.save_ptr > self.max_save_stack {
            self.max_save_stack = self.save_ptr;
        }
    }

    /// Puts an entry on top of the save stack.
    fn push_save_entry(&mut self, entry: SaveEntry) {
        *self.save_entry(self.save_ptr) = entry;
        self.save_ptr += 1;
    }

    /// 274
    pub fn new_save_level(&mut self, c: i32) -> R {
        self.note_save_ptr();
        *self.save_entry(self.save_ptr) = SaveEntry {
            kind: LEVEL_BOUNDARY,
            level: self.cur_group,
            index: self.cur_boundary,
            old: self.group_start(),
        };
        if self.cur_level == MAX_QUARTERWORD {
            return self.overflow("grouping levels", MAX_QUARTERWORD - MIN_QUARTERWORD);
        }
        self.cur_boundary = self.save_ptr;
        self.cur_level += 1;
        self.save_ptr += 1;
        self.cur_group = c;
        if self.tracing_groups() > 0 {
            self.trace_group_start();
        }
        Ok(())
    }

    /// 275
    pub fn eq_destroy(&mut self, w: EqEntry) {
        match i32::from(w.kind) {
            CALL | LONG_CALL | OUTER_CALL | LONG_OUTER_CALL => self.delete_token_ref(w.equiv),
            GLUE_REF => self.delete_glue_ref(w.equiv),
            SHAPE_REF => {
                let q = w.equiv;
                if q != NULL {
                    let n = self.info(q);
                    self.free_node(q, n + n + 1);
                }
            }
            BOX_REF => self.flush_node_list(w.equiv),
            _ => {}
        }
    }

    /// 276. One entry of our save stack holds both words of the original.
    pub fn eq_save(&mut self, p: i32, l: i32) -> R {
        self.note_save_ptr();
        let (kind, old) = if l == LEVEL_ZERO {
            (RESTORE_ZERO, EqEntry::default())
        } else {
            (RESTORE_OLD_VALUE, self.entry(p))
        };
        self.push_save_entry(SaveEntry {
            kind,
            level: l,
            index: p,
            old,
        });
        Ok(())
    }

    /// 277. With the extensions, a value that is there already is not saved again.
    pub fn eq_define(&mut self, p: i32, t: i32, e: i32) -> R {
        let old = self.entry(p);
        if self.config.extended {
            if old.equiv == e && i32::from(old.kind) == t {
                self.trace_assignment(p, "reassigning");
                self.eq_destroy(old);
                return Ok(());
            }
            self.trace_assignment(p, "changing");
        }
        let level = i32::from(old.level);
        if level == self.cur_level {
            self.eq_destroy(old);
        } else if self.cur_level > LEVEL_ONE {
            self.eq_save(p, level)?;
        }
        self.set_entry(
            p,
            EqEntry {
                kind: t as u16,
                level: self.cur_level as u16,
                equiv: e,
            },
        );
        self.trace_assignment(p, "into");
        Ok(())
    }

    /// 278
    pub fn eq_word_define(&mut self, p: i32, w: i32) -> R {
        let old = self.entry(p);
        if self.config.extended {
            if old.equiv == w {
                self.trace_assignment(p, "reassigning");
                return Ok(());
            }
            self.trace_assignment(p, "changing");
        }
        if i32::from(old.level) != self.cur_level {
            self.eq_save(p, i32::from(old.level))?;
        }
        let level = self.cur_level as u16;
        self.set_entry(
            p,
            EqEntry {
                level,
                equiv: w,
                ..old
            },
        );
        self.trace_assignment(p, "into");
        Ok(())
    }

    /// 279
    pub fn geq_define(&mut self, p: i32, t: i32, e: i32) {
        self.trace_assignment(p, "globally changing");
        self.eq_destroy(self.entry(p));
        self.set_entry(
            p,
            EqEntry {
                kind: t as u16,
                level: LEVEL_ONE as u16,
                equiv: e,
            },
        );
        self.trace_assignment(p, "into");
    }

    /// 279
    pub fn geq_word_define(&mut self, p: i32, w: i32) {
        self.trace_assignment(p, "globally changing");
        let level = LEVEL_ONE as u16;
        let old = self.entry(p);
        self.set_entry(
            p,
            EqEntry {
                level,
                equiv: w,
                ..old
            },
        );
        self.trace_assignment(p, "into");
    }

    /// 280. The source origin of the token travels in the unused `old` field.
    pub fn save_for_after(&mut self, t: i32) -> R {
        if self.cur_level > LEVEL_ONE {
            self.note_save_ptr();
            let origin = EqEntry {
                equiv: self.cur_org as i32,
                ..EqEntry::default()
            };
            self.push_save_entry(SaveEntry {
                kind: INSERT_TOKEN,
                level: LEVEL_ZERO,
                index: t,
                old: origin,
            });
        }
        Ok(())
    }

    /// 284
    pub fn restore_trace(&mut self, p: i32, s: &str) {
        self.begin_diagnostic();
        self.print_char(i32::from(b'{'));
        self.print_s(s);
        self.print_char(i32::from(b' '));
        self.show_eqtb(p);
        self.print_char(i32::from(b'}'));
        self.end_diagnostic(false);
    }

    /// 281
    pub fn unsave(&mut self) -> R {
        if self.cur_level <= LEVEL_ONE {
            return self.confusion("curlevel");
        }
        self.cur_level -= 1;
        #[cfg(feature = "luatex")]
        self.char_codes.cat_tables.restore(self.cur_level);
        let mut after_group_list = false;
        // 282
        loop {
            self.save_ptr -= 1;
            let entry = *self.save_entry(self.save_ptr);
            let p = entry.index;
            match entry.kind {
                LEVEL_BOUNDARY => {
                    self.note_group_end();
                    self.cur_group = entry.level;
                    self.cur_boundary = entry.index;
                    return Ok(());
                }
                INSERT_TOKEN => {
                    // 326
                    let (t, org) = (self.cur_tok, self.cur_org);
                    self.cur_tok = p;
                    self.cur_org = entry.old.equiv as u32;
                    if after_group_list {
                        self.prepend_token();
                    } else {
                        self.back_input()?;
                        after_group_list = self.config.extended;
                    }
                    self.cur_tok = t;
                    self.cur_org = org;
                }
                RESTORE_OLD_VALUE => self.restore_entry(p, entry.old),
                _ => self.restore_entry(p, self.eqtb.get(UNDEFINED_CONTROL_SEQUENCE)),
            }
        }
    }

    /// 283. In our table `old` contains the level for all regions.
    fn restore_entry(&mut self, p: Ptr, old: EqEntry) {
        let current = self.entry(p);
        let retain = i32::from(current.level) == LEVEL_ONE;
        let owns_value = p < INT_BASE || p >= crate::charcodes::INTER_CHAR_BASE;
        if retain {
            if owns_value {
                self.eq_destroy(old);
            }
        } else {
            if owns_value {
                self.eq_destroy(current);
            }
            self.set_entry(p, old);
        }
        if self.tracing_restores() > 0 {
            self.restore_trace(p, if retain { "retaining" } else { "restoring" });
        }
    }

    /// 288
    pub fn prepare_mag(&mut self) -> R {
        if self.mag_set > 0 && self.mag() != self.mag_set {
            self.print_err("Incompatible magnification (");
            self.print_int(self.mag());
            self.print_s(");");
            self.print_nl(" the previous value will be retained");
            self.help(&[
                "I can handle only one magnification ratio per job. So I've",
                "reverted to the magnification you used earlier on this run.",
            ]);
            self.int_error(self.mag_set)?;
            self.geq_word_define(INT_BASE + MAG_CODE, self.mag_set);
        }
        if self.mag() <= 0 || self.mag() > 32768 {
            self.print_err("Illegal magnification has been changed to 1000");
            self.help(&["The magnification ratio must be between 1 and 32768."]);
            self.int_error(self.mag())?;
            self.geq_word_define(INT_BASE + MAG_CODE, 1000);
        }
        self.mag_set = self.mag();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_follow_the_gregorian_calendar() {
        assert_eq!(civil_date(0), (1970, 1, 1));
        assert_eq!(civil_date(-1), (1969, 12, 31));
        assert_eq!(civil_date(11_016), (2000, 2, 29));
        assert_eq!(civil_date(11_017), (2000, 3, 1));
        assert_eq!(civil_date(-70_672), (1776, 7, 4));
        assert_eq!(civil_date(47_540), (2100, 2, 28));
        assert_eq!(civil_date(47_541), (2100, 3, 1));
    }

    #[test]
    fn clock_sets_the_date_parameters() {
        let config = Config {
            // 2026-12-28 09:41:30 UTC
            epoch_seconds: 1_798_450_890,
            ..Config::default()
        };
        let mut e = Engine::blank(config, None);
        e.fix_date_and_time();
        assert_eq!((e.year(), e.month(), e.day()), (2026, 12, 28));
        assert_eq!(e.time(), 9 * 60 + 41);

        let mut e = Engine::blank(Config::default(), None);
        e.fix_date_and_time();
        assert_eq!((e.sys_year, e.sys_month, e.sys_day), (1776, 7, 4));
        assert_eq!(e.time(), 720);
    }

    #[test]
    fn groups_restore_local_values_and_keep_global_ones() {
        let mut e = Engine::blank(Config::default(), None);
        e.cur_level = LEVEL_ONE;
        let undefined = EqEntry {
            kind: UNDEFINED_CS as u16,
            ..EqEntry::default()
        };
        for p in [UNDEFINED_CONTROL_SEQUENCE, HASH_BASE, HASH_BASE + 1] {
            e.eqtb.set(p, undefined);
        }
        let (count, hsize) = (COUNT_BASE + 3, DIMEN_BASE + HSIZE_CODE);
        e.set_eq_level(count, LEVEL_ONE);
        e.set_eq_level(hsize, LEVEL_ONE);
        e.eq_word_define(count, 5).unwrap();
        assert_eq!(e.save_ptr, 0);

        e.new_save_level(SIMPLE_GROUP).unwrap();
        e.eq_word_define(count, 6).unwrap();
        e.eq_word_define(count, 7).unwrap();
        e.eq_word_define(hsize, 9).unwrap();
        e.geq_word_define(hsize, 10);
        e.eq_define(HASH_BASE, CHAR_GIVEN, 65).unwrap();
        e.eq_define(HASH_BASE + 1, CHAR_GIVEN, 66).unwrap();
        e.geq_define(HASH_BASE + 1, CHAR_GIVEN, 67);
        assert_eq!((e.save_ptr, e.cur_level), (5, LEVEL_ONE + 1));

        e.unsave().unwrap();
        assert_eq!((e.save_ptr, e.cur_level, e.cur_group), (0, LEVEL_ONE, 0));
        assert_eq!((e.count(3), e.hsize()), (5, 10));
        assert_eq!(e.eq_level(count), LEVEL_ONE);
        assert_eq!(e.eqtb.get(HASH_BASE), undefined);
        assert_eq!(e.equiv(HASH_BASE + 1), 67);
    }
}
