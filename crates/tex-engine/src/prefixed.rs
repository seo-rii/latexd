//! Commands that do not depend on the mode (part 49): assignments, definitions,
//! loading of fonts, `\openin`, messages, case changes and `\show`.

use crate::charcodes::{CLASS_BASE, code_place};
use crate::constants::*;
use crate::extcodes::*;
use crate::host::FileKind;
use crate::state::*;
use crate::strings::EMPTY_STRING;

/// What `prefixed_command` does after an assignment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    /// `goto done`: the token of `\afterassignment` comes next.
    Done,
    /// `return`
    Return,
}

/// The result of 1237.
struct RegisterLocation {
    /// Index in the table of equivalents.
    l: Ptr,
    /// `INT_VAL` to `MU_VAL`
    p: i32,
}

/// 1214: `global`, for the sum `a` of the prefix codes.
#[inline(always)]
fn is_global(a: i32) -> bool {
    a & 4 != 0
}

/// 1214: does the sum `a` of the prefix codes contain `\protected`?
#[inline(always)]
fn is_protected(a: i32) -> bool {
    a >= PROTECTED_CODE
}

#[inline(always)]
fn odd(n: i32) -> bool {
    n & 1 != 0
}

impl Engine {
    // 1211
    pub fn prefixed_command(&mut self) -> R {
        let mut a = 0;
        while self.cur_cmd == PREFIX {
            if !odd(a / self.cur_chr) {
                a += self.cur_chr;
            }
            self.next_non_blank_non_relax()?;
            if self.cur_cmd <= MAX_NON_PREFIXED_COMMAND {
                // 1212
                self.print_err("You can't use a prefix with `");
                self.print_cmd_chr(self.cur_cmd, self.cur_chr);
                self.print_char(i32::from(b'\''));
                self.help(&[if self.config.extended {
                    "I'll pretend you didn't say \\long or \\outer or \\global or \\protected."
                } else {
                    "I'll pretend you didn't say \\long or \\outer or \\global."
                }]);
                return self.back_error();
            }
            if self.tracing_commands() > 2 {
                self.show_cur_cmd_chr();
            }
        }
        if (self.cur_cmd, self.cur_chr) == (READ_TO_CS, PAR_TOKEN_NAME_CODE) && a == 0 {
            return self.set_par_token_name();
        }
        // 1213
        let allow_protected = self.cur_cmd == DEF;
        #[cfg(feature = "luatex")]
        let allow_protected = allow_protected
            || (self.cur_cmd == SHORTHAND_DEF
                && self.cur_chr == crate::luatex::LUA_DEF
                && a % 4 == 0);
        if !allow_protected && (a % 4 != 0 || is_protected(a)) {
            self.print_err("You can't use `");
            self.print_esc("long");
            self.print_s("' or `");
            self.print_esc("outer");
            if self.config.extended {
                self.print_s("' or `");
                self.print_esc("protected");
            }
            self.print_s("' with `");
            self.print_cmd_chr(self.cur_cmd, self.cur_chr);
            self.print_char(i32::from(b'\''));
            self.help(&[if self.config.extended {
                "I'll pretend you didn't say \\long or \\outer or \\protected here."
            } else {
                "I'll pretend you didn't say \\long or \\outer here."
            }]);
            self.error()?;
        }
        // 1214
        let global_defs = self.global_defs();
        if global_defs < 0 {
            if is_global(a) {
                a -= 4;
            }
        } else if global_defs > 0 && !is_global(a) {
            a += 4;
        }
        if self.assignment(a)? == After::Return {
            return Ok(());
        }
        // 1269
        if self.after_token != 0 {
            self.cur_tok = self.after_token;
            self.cur_org = self.after_token_org;
            self.back_input()?;
            self.after_token = 0;
        }
        Ok(())
    }

    // 1214
    #[inline]
    fn define(&mut self, a: i32, p: Ptr, t: i32, e: i32) -> R {
        if is_global(a) {
            self.geq_define(p, t, e);
            Ok(())
        } else {
            self.eq_define(p, t, e)
        }
    }

    // 1214
    #[inline]
    fn word_define(&mut self, a: i32, p: Ptr, w: i32) -> R {
        #[cfg(feature = "luatex")]
        if p == crate::luatex::catcodes::SELECT
            && self.config.program == Program::LuaTex
            && !self.char_codes.cat_tables.known(w)
        {
            return self.invalid_cat_table();
        }
        if is_global(a) {
            self.geq_word_define(p, w);
            Ok(())
        } else {
            self.eq_word_define(p, w)
        }
    }

    /// 1211: the big switch of `prefixed_command`.
    fn assignment(&mut self, a: i32) -> R<After> {
        match self.cur_cmd {
            // 1217
            SET_FONT => self.define(a, CUR_FONT_LOC, DATA, self.cur_chr)?,
            // 1218
            DEF => {
                let mut a = a;
                if odd(self.cur_chr) && !is_global(a) && self.global_defs() >= 0 {
                    a += 4;
                }
                let e = self.cur_chr >= 2;
                self.get_r_token()?;
                let p = self.cur_cs;
                self.scan_toks(true, e)?;
                if is_protected(a) {
                    let mark = self.get_avail();
                    self.set_info(mark, PROTECTED_TOKEN);
                    self.set_link(mark, self.link(self.def_ref));
                    self.set_link(self.def_ref, mark);
                }
                self.define(a, p, CALL + a % 4, self.def_ref)?;
            }
            // 1221
            LET => self.let_command(a)?,
            // 1224
            SHORTHAND_DEF => self.shorthand_definition(a)?,
            // 1225
            READ_TO_CS if self.cur_chr != PAR_TOKEN_NAME_CODE => {
                let as_characters = self.cur_chr == READ_LINE_CODE;
                self.scan_int()?;
                let n = self.cur_val;
                if !self.scan_keyword("to")? {
                    self.print_err("Missing `to' inserted");
                    self.help(&[
                        "You should have said `\\read<number> to \\cs'.",
                        "I'm going to look for the \\cs now.",
                    ]);
                    self.error()?;
                }
                self.get_r_token()?;
                let p = self.cur_cs;
                self.read_toks(n, p, as_characters)?;
                self.define(a, p, CALL, self.cur_val)?;
            }
            // 1226
            TOKS_REGISTER | ASSIGN_TOKS => self.assign_token_list(a)?,
            // 1228
            ASSIGN_INT => {
                let p = self.cur_chr;
                self.scan_optional_equals()?;
                self.scan_int()?;
                self.word_define(a, p, self.cur_val)?;
            }
            ASSIGN_DIMEN => {
                let p = self.cur_chr;
                self.scan_optional_equals()?;
                self.scan_normal_dimen()?;
                self.word_define(a, p, self.cur_val)?;
            }
            ASSIGN_GLUE | ASSIGN_MU_GLUE => {
                let p = self.cur_chr;
                let level = if self.cur_cmd == ASSIGN_MU_GLUE {
                    MU_VAL
                } else {
                    GLUE_VAL
                };
                self.scan_optional_equals()?;
                self.scan_glue(level)?;
                self.trap_zero_glue();
                self.define(a, p, GLUE_REF, self.cur_val)?;
            }
            // 1232
            DEF_CODE => self.assign_character_code(a)?,
            // 1234
            DEF_FAMILY => {
                let p = self.scan_family_place(self.cur_chr)?;
                self.scan_optional_equals()?;
                self.scan_font_ident()?;
                self.define(a, p, DATA, self.cur_val)?;
            }
            // 1235
            REGISTER | ADVANCE | MULTIPLY | DIVIDE => self.do_register_command(a)?,
            // 1241
            SET_BOX => {
                self.scan_register_num()?;
                let n = if is_global(a) {
                    MAX_REGISTERS + self.cur_val
                } else {
                    self.cur_val
                };
                self.scan_optional_equals()?;
                if self.set_box_allowed {
                    self.scan_box(BOX_FLAG + n)?;
                } else {
                    self.print_err("Improper ");
                    self.print_esc("setbox");
                    self.help(&[
                        "Sorry, \\setbox is not allowed after \\halign in a display,",
                        "or between \\accent and an accented character.",
                    ]);
                    self.error()?;
                }
            }
            // 1242
            SET_AUX => self.alter_aux()?,
            SET_PREV_GRAF => self.alter_prev_graf()?,
            SET_PAGE_DIMEN => self.alter_page_so_far()?,
            SET_PAGE_INT => self.alter_integer()?,
            SET_BOX_DIMEN => self.alter_box_dimen()?,
            // 1248
            SET_SHAPE => self.assign_paragraph_shape(a)?,
            // 1252
            HYPH_DATA => {
                if self.cur_chr != 1 {
                    self.new_hyph_exceptions()?;
                } else if self.config.ini {
                    self.new_patterns()?;
                } else {
                    self.print_err("Patterns can be loaded only by INITEX");
                    self.help(&[]);
                    self.error()?;
                    loop {
                        self.get_token()?; // flush the patterns
                        if self.cur_cmd == RIGHT_BRACE {
                            break;
                        }
                    }
                    return Ok(After::Return);
                }
            }
            // 1253
            ASSIGN_FONT_DIMEN => {
                self.find_font_dimen(true)?;
                let k = self.cur_val;
                self.scan_optional_equals()?;
                self.scan_normal_dimen()?;
                self.font_info.ensure(k);
                self.font_info.set(k, Word::of_int(self.cur_val));
            }
            ASSIGN_FONT_INT => {
                let n = self.cur_chr;
                self.scan_font_ident()?;
                let f = self.cur_val;
                if n > 1 {
                    self.assign_font_code(n, f)?;
                    return Ok(After::Done);
                }
                self.scan_optional_equals()?;
                self.scan_int()?;
                let value = self.cur_val;
                if n == 0 {
                    self.fnt_mut(f).hyphen_char = value;
                } else {
                    self.fnt_mut(f).skew_char = value;
                }
            }
            // 1256
            DEF_FONT => self.new_font(a)?,
            // 1264
            SET_INTERACTION => self.new_interaction(self.cur_chr),
            _ => return self.confusion("prefix"),
        }
        Ok(After::Done)
    }

    // 1215
    pub fn get_r_token(&mut self) -> R {
        loop {
            loop {
                self.get_token()?;
                if self.cur_tok != SPACE_TOKEN {
                    break;
                }
            }
            if self.cur_cs != 0 && self.cur_cs <= FROZEN_CONTROL_SEQUENCE {
                return Ok(());
            }
            self.print_err("Missing control sequence inserted");
            self.help(&[
                "Please don't say `\\def cs{...}', say `\\def\\cs{...}'.",
                "I've inserted an inaccessible control sequence so that your",
                "definition will be completed without mixing me up too badly.",
                "You can recover graciously from this error, if you're",
                "careful; see exercise 27.2 in The TeXbook.",
            ]);
            if self.cur_cs == 0 {
                self.back_input()?;
            }
            self.cur_tok = CS_TOKEN_FLAG + FROZEN_PROTECTION;
            self.ins_error()?;
        }
    }

    // 1221
    fn let_command(&mut self, a: i32) -> R {
        let n = self.cur_chr;
        self.get_r_token()?;
        let p = self.cur_cs;
        if n == NORMAL {
            loop {
                self.get_token()?;
                if self.cur_cmd != SPACER {
                    break;
                }
            }
            if self.cur_tok == OTHER_TOKEN + i32::from(b'=') {
                self.get_token()?;
                if self.cur_cmd == SPACER {
                    self.get_token()?;
                }
            }
        } else {
            self.get_token()?;
            let (q, org) = (self.cur_tok, self.cur_org);
            self.get_token()?;
            self.back_input()?;
            self.cur_tok = q;
            self.cur_org = org;
            self.back_input()?; // `cur_cmd` and `cur_chr` still belong to the second token
        }
        if self.cur_cmd >= CALL {
            self.add_token_ref(self.cur_chr);
        }
        self.define(a, p, self.cur_cmd, self.cur_chr)
    }

    // 1224
    fn shorthand_definition(&mut self, a: i32) -> R {
        let n = self.cur_chr;
        self.get_r_token()?;
        let p = self.cur_cs;
        self.define(a, p, RELAX, NO_CHAR)?;
        self.scan_optional_equals()?;
        match n {
            #[cfg(feature = "luatex")]
            crate::luatex::attributes::DEF_CODE => {
                let place = self.scan_attribute_place()?;
                self.define(a, p, ASSIGN_INT, place)
            }
            #[cfg(feature = "luatex")]
            crate::luatex::LUA_DEF => {
                self.scan_int()?;
                if !(0..=i32::MAX - crate::luatex::SLOT_BASE).contains(&self.cur_val) {
                    self.print_err("Invalid Lua function number");
                    self.help(&["Use a nonnegative Lua function number."]);
                    return self.error();
                }
                let cmd = if is_protected(a) { EXTENSION } else { CONVERT };
                self.define(a, p, cmd, crate::luatex::SLOT_BASE + self.cur_val)
            }
            CHAR_DEF_CODE => {
                self.scan_char_num()?;
                self.define(a, p, CHAR_GIVEN, self.cur_val)
            }
            crate::xetexcodes::UMATHCHAR | crate::xetexcodes::UMATHCHARNUM => {
                let code = self.scan_umath_value(n == crate::xetexcodes::UMATHCHAR)?;
                self.define(a, p, MATH_GIVEN, crate::xetexcodes::encode_given(code))
            }
            MATH_CHAR_DEF_CODE => {
                self.scan_fifteen_bit_int()?;
                self.define(a, p, MATH_GIVEN, self.cur_val)
            }
            _ => {
                self.scan_register_num()?;
                let k = self.cur_val;
                match n {
                    COUNT_DEF_CODE => self.define(a, p, ASSIGN_INT, COUNT_BASE + k),
                    DIMEN_DEF_CODE => self.define(a, p, ASSIGN_DIMEN, SCALED_BASE + k),
                    SKIP_DEF_CODE => self.define(a, p, ASSIGN_GLUE, SKIP_BASE + k),
                    MU_SKIP_DEF_CODE => self.define(a, p, ASSIGN_MU_GLUE, MU_SKIP_BASE + k),
                    TOKS_DEF_CODE => self.define(a, p, ASSIGN_TOKS, TOKS_BASE + k),
                    _ => Ok(()),
                }
            }
        }
    }

    // 1226
    fn assign_token_list(&mut self, a: i32) -> R {
        let q = self.cur_cs;
        let p = if self.cur_cmd == TOKS_REGISTER {
            self.scan_toks_register(self.cur_chr)?
        } else {
            self.cur_chr
        };
        self.scan_optional_equals()?;
        self.next_non_blank_non_relax()?;
        if self.cur_cmd != LEFT_BRACE {
            // 1227
            if self.cur_cmd == TOKS_REGISTER {
                self.cur_chr = self.scan_toks_register(self.cur_chr)?;
                self.cur_cmd = ASSIGN_TOKS;
            }
            if self.cur_cmd == ASSIGN_TOKS {
                let q = self.entry(self.cur_chr).equiv;
                return if q == NULL {
                    self.define(a, p, UNDEFINED_CS, NULL)
                } else {
                    self.add_token_ref(q);
                    self.define(a, p, CALL, q)
                };
            }
        }
        self.back_input()?;
        self.cur_cs = q;
        let mut q = self.scan_toks(false, false)?;
        if self.link(self.def_ref) == NULL {
            // empty list: revert to the default
            self.define(a, p, UNDEFINED_CS, NULL)?;
            self.free_avail(self.def_ref);
            return Ok(());
        }
        if p == OUTPUT_ROUTINE_LOC {
            // enclose in curlies
            let r = self.get_avail();
            self.set_link(q, r);
            self.set_info(r, RIGHT_BRACE_TOKEN + i32::from(b'}'));
            q = self.get_avail();
            self.set_info(q, LEFT_BRACE_TOKEN + i32::from(b'{'));
            self.set_link(q, self.link(self.def_ref));
            self.set_link(self.def_ref, q);
        }
        self.define(a, p, CALL, self.def_ref)
    }

    // 1229
    pub fn trap_zero_glue(&mut self) {
        let p = self.cur_val;
        if self.width(p) == 0 && self.stretch(p) == 0 && self.shrink(p) == 0 {
            self.add_glue_ref(ZERO_GLUE);
            self.delete_glue_ref(p);
            self.cur_val = ZERO_GLUE;
        }
    }

    /// Delimiters use a marker followed by the eight family bits and
    /// the character. A classic pair of small and large glyphs has no marker.
    pub(crate) fn scan_udel_value(&mut self) -> R<i32> {
        self.scan_family()?;
        let family = self.cur_val;
        self.scan_char_num()?;
        Ok(crate::xetexcodes::EXTENDED_DELIMITER | (family << 21) | self.cur_val)
    }

    /// Read the same three fields or packed signed number for assignments,
    /// math character definitions and direct use in a formula.
    pub(crate) fn scan_umath_value(&mut self, separate: bool) -> R<i32> {
        use crate::xetexcodes::ACTIVE_UMATH;
        Ok(if separate {
            self.scan_bounded_int(
                7,
                "Bad math class",
                "Since I expected to read a number between 0 and 7,",
            )?;
            let class = self.cur_val;
            self.scan_family()?;
            let family = self.cur_val;
            self.scan_char_num()?;
            family << 24 | class << 21 | self.cur_val
        } else {
            self.scan_int()?;
            if self.cur_val & ACTIVE_UMATH == ACTIVE_UMATH && self.cur_val != ACTIVE_UMATH {
                self.print_err("Bad active XeTeX math code");
                self.help(&[
                    "Since I ignore class and family for active math chars,",
                    "I changed this one to \"1FFFFF.",
                ]);
                self.int_error(self.cur_val)?;
                ACTIVE_UMATH
            } else {
                self.cur_val
            }
        })
    }

    // 1232
    fn assign_character_code(&mut self, a: i32) -> R {
        // 1233
        use crate::xetexcodes::{UDELCODE, UDELCODENUM, UMATHCODE, UMATHCODENUM};
        let base = self.cur_chr;
        if matches!(base, UDELCODE | UDELCODENUM) {
            self.scan_char_num()?;
            let p = code_place(DEL_CODE_BASE, self.cur_val);
            self.scan_optional_equals()?;
            let value = if base == UDELCODE {
                self.scan_udel_value()?
            } else {
                self.scan_int()?;
                self.cur_val
            };
            return self.word_define(a, p, value);
        }
        if matches!(base, UMATHCODE | UMATHCODENUM) {
            self.scan_char_num()?;
            let p = code_place(MATH_CODE_BASE, self.cur_val);
            self.scan_optional_equals()?;
            let value = self.scan_umath_value(base == UMATHCODE)?;
            return self.define(a, p, DATA, value);
        }
        let n = match base {
            CAT_CODE_BASE => MAX_CHAR_CODE,
            MATH_CODE_BASE => 0o100000,
            SF_CODE_BASE => 0o77777,
            DEL_CODE_BASE => 0o77777777,
            _ if self.unicode => MAX_CHAR,
            _ => 255,
        };
        self.scan_char_num()?;
        let character = self.cur_val;
        let p = code_place(base, character);
        self.scan_optional_equals()?;
        if base == CLASS_BASE {
            self.scan_bounded_int(
                4096,
                "Bad character class",
                "A character class must be between 0 and 4096.",
            )?;
            return self.define(a, p, DATA, self.cur_val);
        }
        self.scan_int()?;
        if (self.cur_val < 0 && base != DEL_CODE_BASE) || self.cur_val > n {
            self.print_err("Invalid code (");
            self.print_int(self.cur_val);
            if base != DEL_CODE_BASE {
                self.print_s("), should be in the range 0..");
            } else {
                self.print_s("), should be at most ");
            }
            self.print_int(n);
            self.help(&["I'm going to use 0 instead of that illegal code value."]);
            self.error()?;
            self.cur_val = 0;
        }
        #[cfg(feature = "luatex")]
        if base == CAT_CODE_BASE && self.config.program == Program::LuaTex {
            let table = self.equiv(crate::luatex::catcodes::SELECT);
            self.lua_set_cat_code(table, character, self.cur_val, is_global(a));
            return Ok(());
        }
        if base == MATH_CODE_BASE && self.unicode {
            self.cur_val = crate::xetexcodes::extend_math(self.cur_val);
        }
        if base != DEL_CODE_BASE {
            self.define(a, p, DATA, self.cur_val)
        } else {
            self.word_define(a, p, self.cur_val)
        }
    }

    // 1236
    pub fn do_register_command(&mut self, a: i32) -> R {
        let q = self.cur_cmd;
        let Some(RegisterLocation { l, p }) = self.find_register(q)? else {
            return Ok(());
        };
        if q == REGISTER {
            self.scan_optional_equals()?;
        } else {
            self.scan_keyword("by")?;
        }
        self.arith_error = false;
        if q < MULTIPLY {
            // 1238
            if p < GLUE_VAL {
                if p == INT_VAL {
                    self.scan_int()?;
                } else {
                    self.scan_normal_dimen()?;
                }
                if q == ADVANCE {
                    self.cur_val = self.cur_val.wrapping_add(self.register_value(l));
                }
            } else {
                self.scan_glue(p)?;
                if q == ADVANCE {
                    self.add_glue_to_cur_val(l);
                }
            }
        } else {
            self.multiply_or_divide(q, l, p)?;
        }
        if self.arith_error {
            self.print_err("Arithmetic overflow");
            self.help(&[
                "I can't carry out that multiplication or division,",
                "since the result is out of range.",
            ]);
            if p >= GLUE_VAL {
                self.delete_glue_ref(self.cur_val);
            }
            return self.error();
        }
        if p < GLUE_VAL {
            self.word_define(a, l, self.cur_val)
        } else {
            self.trap_zero_glue();
            self.define(a, l, GLUE_REF, self.cur_val)
        }
    }

    /// 1237: the register that the command `q` is about. `None` after an error.
    fn find_register(&mut self, q: i32) -> R<Option<RegisterLocation>> {
        if q != REGISTER {
            self.get_x_token()?;
            if self.cur_cmd >= ASSIGN_INT && self.cur_cmd <= ASSIGN_MU_GLUE {
                return Ok(Some(RegisterLocation {
                    l: self.cur_chr,
                    p: self.cur_cmd - ASSIGN_INT,
                }));
            }
            if self.cur_cmd != REGISTER {
                self.print_err("You can't use `");
                self.print_cmd_chr(self.cur_cmd, self.cur_chr);
                self.print_s("' after ");
                self.print_cmd_chr(q, 0);
                self.help(&["I'm forgetting what you said and not changing anything."]);
                self.error()?;
                return Ok(None);
            }
        }
        let p = self.cur_chr;
        #[cfg(feature = "luatex")]
        if p == crate::luatex::attributes::REGISTER_CODE {
            return Ok(Some(RegisterLocation {
                l: self.scan_attribute_place()?,
                p: INT_VAL,
            }));
        }
        self.scan_register_num()?;
        let base = match p {
            INT_VAL => COUNT_BASE,
            DIMEN_VAL => SCALED_BASE,
            GLUE_VAL => SKIP_BASE,
            _ => MU_SKIP_BASE,
        };
        Ok(Some(RegisterLocation {
            l: base + self.cur_val,
            p,
        }))
    }

    /// 1239: adds the glue at `l` to the glue specification `cur_val`.
    fn add_glue_to_cur_val(&mut self, l: Ptr) {
        let q = self.new_spec(self.cur_val);
        let r = self.equiv(l);
        self.delete_glue_ref(self.cur_val);
        self.set_width(q, self.width(q).wrapping_add(self.width(r)));
        if self.stretch(q) == 0 {
            self.set_stretch_order(q, NORMAL);
        }
        if self.stretch_order(q) == self.stretch_order(r) {
            self.set_stretch(q, self.stretch(q).wrapping_add(self.stretch(r)));
        } else if self.stretch_order(q) < self.stretch_order(r) && self.stretch(r) != 0 {
            self.set_stretch(q, self.stretch(r));
            self.set_stretch_order(q, self.stretch_order(r));
        }
        if self.shrink(q) == 0 {
            self.set_shrink_order(q, NORMAL);
        }
        if self.shrink_order(q) == self.shrink_order(r) {
            self.set_shrink(q, self.shrink(q).wrapping_add(self.shrink(r)));
        } else if self.shrink_order(q) < self.shrink_order(r) && self.shrink(r) != 0 {
            self.set_shrink(q, self.shrink(r));
            self.set_shrink_order(q, self.shrink_order(r));
        }
        self.cur_val = q;
    }

    /// 105: `nx_plus_y(n, x, 0)`
    fn scaled_product(&mut self, n: Scaled, x: i32) -> Scaled {
        self.mult_and_add(n, x, 0, MAX_DIMEN)
    }

    // 1240
    fn multiply_or_divide(&mut self, q: i32, l: Ptr, p: i32) -> R {
        self.scan_int()?;
        let n = self.cur_val;
        if p < GLUE_VAL {
            let old = self.register_value(l);
            self.cur_val = if q != MULTIPLY {
                self.x_over_n(old, n)
            } else if p == INT_VAL {
                self.mult_and_add(old, n, 0, INFINITY)
            } else {
                self.scaled_product(old, n)
            };
            return Ok(());
        }
        let s = self.equiv(l);
        let r = self.new_spec(s);
        let (width, stretch, shrink) = (self.width(s), self.stretch(s), self.shrink(s));
        let (width, stretch, shrink) = if q == MULTIPLY {
            (
                self.scaled_product(width, n),
                self.scaled_product(stretch, n),
                self.scaled_product(shrink, n),
            )
        } else {
            (
                self.x_over_n(width, n),
                self.x_over_n(stretch, n),
                self.x_over_n(shrink, n),
            )
        };
        self.set_width(r, width);
        self.set_stretch(r, stretch);
        self.set_shrink(r, shrink);
        self.cur_val = r;
        Ok(())
    }

    // 1243
    pub fn alter_aux(&mut self) -> R {
        if self.cur_chr != self.cur_list.mode.abs() {
            return self.report_illegal_case();
        }
        let c = self.cur_chr;
        self.scan_optional_equals()?;
        if c == VMODE {
            self.scan_normal_dimen()?;
            self.cur_list.prev_depth = self.cur_val;
        } else {
            self.scan_int()?;
            if self.cur_val <= 0 || self.cur_val > 32767 {
                self.print_err("Bad space factor");
                self.help(&["I allow only values in the range 1..32767 here."]);
                self.int_error(self.cur_val)?;
            } else {
                self.cur_list.space_factor = self.cur_val;
            }
        }
        Ok(())
    }

    // 1244
    pub fn alter_prev_graf(&mut self) -> R {
        self.scan_optional_equals()?;
        self.scan_int()?;
        if self.cur_val < 0 {
            self.print_err("Bad ");
            self.print_esc("prevgraf");
            self.help(&["I allow only nonnegative values here."]);
            return self.int_error(self.cur_val);
        }
        // The innermost vertical list; `cur_list` counts as the last level.
        let value = self.cur_val;
        if self.cur_list.mode.abs() == VMODE {
            self.cur_list.prev_graf = value;
        } else if let Some(list) = self
            .nest
            .iter_mut()
            .rev()
            .find(|list| list.mode.abs() == VMODE)
        {
            list.prev_graf = value;
        }
        Ok(())
    }

    // 1245
    pub fn alter_page_so_far(&mut self) -> R {
        let c = self.cur_chr;
        self.scan_optional_equals()?;
        self.scan_normal_dimen()?;
        self.page_so_far[c as usize] = self.cur_val;
        Ok(())
    }

    // 1246
    pub fn alter_integer(&mut self) -> R {
        let c = self.cur_chr;
        if c == INTERACTION_MODE_CODE {
            return self.set_interaction_mode();
        }
        self.scan_optional_equals()?;
        self.scan_int()?;
        if c == 0 {
            self.ship.dead_cycles = self.cur_val;
        } else {
            self.insert_penalties = self.cur_val;
        }
        Ok(())
    }

    // 1247
    pub fn alter_box_dimen(&mut self) -> R {
        let c = self.cur_chr;
        self.scan_register_num()?;
        let b = self.cur_val;
        self.scan_optional_equals()?;
        self.scan_normal_dimen()?;
        if self.box_(b) != NULL {
            self.set_mem_sc(self.box_(b) + c, self.cur_val);
        }
        Ok(())
    }

    // 1248
    fn assign_paragraph_shape(&mut self, a: i32) -> R {
        if self.cur_chr >= INTER_LINE_PENALTIES_LOC {
            let loc = self.cur_chr;
            let p = self.scan_penalties()?;
            return self.define(a, loc, SHAPE_REF, p);
        }
        self.scan_optional_equals()?;
        self.scan_int()?;
        let n = self.cur_val;
        let mut p = NULL;
        if n > 0 {
            // `get_node` cannot report that there is no room for a very long shape.
            let room = HI_BASE - self.lo_mem_max;
            if n >= room / 2 {
                return self.overflow("main memory size", MEM_END_MAX);
            }
            p = self.get_node(2 * n + 1);
            self.set_info(p, n);
            for j in 1..=n {
                self.scan_normal_dimen()?;
                self.set_mem_sc(p + 2 * j - 1, self.cur_val); // indentation
                self.scan_normal_dimen()?;
                self.set_mem_sc(p + 2 * j, self.cur_val); // width
            }
        }
        self.define(a, PAR_SHAPE_LOC, SHAPE_REF, p)
    }

    // 1257
    pub fn new_font(&mut self, a: i32) -> R {
        let command = self.cur_chr;
        if self.job_name == 0 {
            self.open_log_file()?; // avoid confusing `texput` with the font name
        }
        self.get_r_token()?;
        let u = self.cur_cs;
        let t = if let Some(c) = self.active_character(u) {
            let old_setting = self.selector;
            self.selector = NEW_STRING;
            self.print_s("FONT");
            self.print_character(c);
            self.selector = old_setting;
            self.make_string()
        } else if u >= HASH_BASE {
            self.cs_text(u)
        } else if u == NULL_CS {
            self.new_string("FONT")
        } else {
            u - SINGLE_BASE
        };
        self.define(a, u, SET_FONT, NULL_FONT)?;
        let f = if command == 0 {
            self.scan_optional_equals()?;
            self.scan_file_name()?;
            let s = self.scan_font_size()?;
            self.load_font_definition(u, s)?
        } else {
            self.derived_font(command, u)?
        };
        if self.config.extended {
            self.define(a, u, SET_FONT, f)?;
        } else {
            self.set_equiv(u, f);
        }
        self.eqtb.set(FONT_ID_BASE + f, self.eqtb.get(u));
        self.set_cs_text(FONT_ID_BASE + f, t);
        Ok(())
    }

    /// 1258: the size of a new font, or the negative of its magnification.
    fn scan_font_size(&mut self) -> R<Scaled> {
        self.name_in_progress = true; // this keeps `cur_name` from being changed
        let mut s = -1000;
        if self.scan_keyword("at")? {
            // 1259
            self.scan_normal_dimen()?;
            s = self.cur_val;
            if s <= 0 || s >= 0o1000000000 {
                self.print_err("Improper `at' size (");
                self.print_scaled(s);
                self.print_s("pt), replaced by 10pt");
                self.help(&[
                    "I can only handle fonts at positive sizes that are",
                    "less than 2048pt, so I've changed what you said to 10pt.",
                ]);
                self.error()?;
                s = 10 * UNITY;
            }
        } else if self.scan_keyword("scaled")? {
            self.scan_int()?;
            if self.cur_val <= 0 || self.cur_val > 32768 {
                self.print_err("Illegal magnification has been changed to 1000");
                self.help(&["The magnification ratio must be between 1 and 32768."]);
                self.int_error(self.cur_val)?;
            } else {
                s = -self.cur_val;
            }
        }
        self.name_in_progress = false;
        Ok(s)
    }

    fn load_font_definition(&mut self, u: i32, s: Scaled) -> R<i32> {
        #[cfg(feature = "luatex")]
        if self.lua.callbacks & crate::luatex::DEFINE_FONT != 0 {
            return self.lua_define_font(u, s);
        }
        // TFM lookup ignores the extension, both in memory and on disk.
        // Explicit LuaTeX font requests must bypass both lookups.
        #[cfg(all(feature = "luatex", feature = "opentype"))]
        if self.config.program == Program::LuaTex {
            self.pack_cur_name();
            if crate::nativefont::explicit_lua_font(&self.name_of_file) {
                return self.read_native_font(u, s);
            }
        }
        match self.find_loaded_font(s) {
            Some(f) => Ok(f),
            None => self.read_font_info(u, self.cur_name, self.cur_area, s),
        }
    }

    /// 1260: the internal number of the font `cur_name` in `cur_area` with size `s`,
    /// if it is loaded already.
    fn find_loaded_font(&mut self, s: Scaled) -> Option<i32> {
        let flushable_string = self.str_ptr - 1;
        for f in FONT_BASE + 1..=self.font_ptr {
            if self.str_eq_str(self.fnt(f).name, self.cur_name)
                && self.str_eq_str(self.fnt(f).area, self.cur_area)
            {
                if self.cur_name == flushable_string {
                    self.flush_string();
                    self.cur_name = self.fnt(f).name;
                }
                let size = if s > 0 {
                    s
                } else {
                    self.xn_over_d(self.fnt(f).dsize, -s, 1000)
                };
                if size == self.fnt(f).size {
                    return Some(f);
                }
            }
        }
        None
    }

    // 1265
    pub fn new_interaction(&mut self, mode: i32) {
        self.print_ln();
        self.interaction = mode;
        // 75
        self.selector = if self.interaction == BATCH_MODE {
            NO_PRINT
        } else {
            TERM_ONLY
        };
        if self.log_opened {
            self.selector += 2;
        }
    }

    // 1270
    pub fn do_assignments(&mut self) -> R {
        loop {
            self.next_non_blank_non_relax()?;
            if self.cur_cmd <= MAX_NON_PREFIXED_COMMAND {
                return Ok(());
            }
            self.set_box_allowed = false;
            self.prefixed_command()?;
            self.set_box_allowed = true;
        }
    }

    // 1275
    pub fn open_or_close_in(&mut self) -> R {
        let c = self.cur_chr;
        self.scan_four_bit_int()?;
        let n = self.cur_val as usize;
        if self.read_open[n] != CLOSED {
            self.read_file[n] = None;
            self.read_open[n] = CLOSED;
        }
        if c != 0 {
            self.scan_optional_equals()?;
            self.scan_file_name()?;
            let has_extension = self.cur_ext != EMPTY_STRING;
            let file = if self.config.extended {
                // The names that `\input` tries, as in TeX Live.
                self.open_input_file(has_extension)
            } else {
                if !has_extension {
                    self.cur_ext = self.new_string(".tex");
                }
                self.pack_cur_name();
                self.open_in(FileKind::Tex)
            };
            if file.is_some() {
                self.read_file[n] = file;
                self.read_open[n] = JUST_OPEN;
            }
        }
        Ok(())
    }

    // 1279
    pub fn issue_message(&mut self) -> R {
        let c = self.cur_chr;
        let p = self.scan_toks(false, true)?;
        self.set_link(GARBAGE, p);
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        self.token_show(self.def_ref);
        self.selector = old_setting;
        self.flush_list(self.def_ref);
        let s = self.make_string();
        if c == 0 {
            // 1280
            if self.term_offset + self.str_length(s) > self.config.max_print_line - 2 {
                self.print_ln();
            } else if self.term_offset > 0 || self.file_offset > 0 {
                self.print_char(i32::from(b' '));
            }
            self.slow_print(s);
        } else {
            // 1283
            self.print_err("");
            self.slow_print(s);
            if self.err_help() != NULL {
                self.use_err_help = true;
            } else if self.long_help_seen {
                self.help(&["(That was another \\errmessage.)"]);
            } else {
                if self.interaction < ERROR_STOP_MODE {
                    self.long_help_seen = true;
                }
                self.help(&[
                    "This error message was generated by an \\errmessage",
                    "command, so I can't give any explicit help.",
                    "Pretend that you're Hercule Poirot: Examine all clues,",
                    "and deduce the truth by order and method.",
                ]);
            }
            self.error()?;
            self.use_err_help = false;
        }
        self.flush_string();
        Ok(())
    }

    // 1284
    pub fn give_err_help(&mut self) {
        self.token_show(self.err_help());
    }

    // 1288
    pub fn shift_case(&mut self) -> R {
        let b = self.cur_chr;
        self.scan_toks(false, false)?;
        let mut p = self.link(self.def_ref);
        while p != NULL {
            // 1289
            let t = self.info(p);
            let c = if t < CS_TOKEN_FLAG {
                Some(t & CHAR_MASK)
            } else {
                self.active_character(t - CS_TOKEN_FLAG)
            };
            let changed = c.map_or(0, |c| self.code(b, c));
            if changed != 0 {
                self.use_line_digit(self.origin(p));
                let t = if t < CS_TOKEN_FLAG {
                    (t & !CHAR_MASK) + changed
                } else {
                    CS_TOKEN_FLAG + self.active_control_sequence(changed)
                };
                self.set_info(p, t);
            }
            p = self.link(p);
        }
        self.back_list(self.link(self.def_ref))?;
        self.free_avail(self.def_ref); // omit the reference count
        Ok(())
    }

    // 1293
    pub fn show_whatever(&mut self) -> R {
        let code = self.cur_chr;
        let old_setting = self.selector;
        match code {
            SHOW_LISTS_CODE => {
                self.select_show_stream();
                self.begin_diagnostic();
                self.show_activities();
                self.finish_show();
            }
            SHOW_GROUPS_CODE | SHOW_IFS_CODE => {
                self.select_show_stream();
                self.begin_diagnostic();
                if code == SHOW_GROUPS_CODE {
                    self.show_save_groups();
                } else {
                    self.show_conditions();
                }
                self.finish_show();
            }
            SHOW_BOX_CODE => {
                // 1296
                self.scan_register_num()?;
                self.select_show_stream();
                self.begin_diagnostic();
                self.print_nl("> \\box");
                self.print_int(self.cur_val);
                self.print_char(i32::from(b'='));
                if self.box_(self.cur_val) == NULL {
                    self.print_s("void");
                } else {
                    self.show_box(self.box_(self.cur_val));
                }
                self.finish_show();
            }
            SHOW_CODE => {
                // 1294
                self.get_token()?;
                self.select_show_stream();
                self.print_nl("> ");
                if self.cur_cs != 0 {
                    self.sprint_cs(self.cur_cs);
                    self.print_char(i32::from(b'='));
                }
                self.print_meaning();
            }
            _ => {
                // 1297
                if code == SHOW_TOKENS_CODE {
                    self.cur_chr = UNEXPANDED_CODE;
                    self.tokens_of_the()?;
                } else {
                    self.the_toks()?;
                }
                self.select_show_stream();
                self.print_nl("> ");
                self.token_show(TEMP_HEAD);
                self.flush_list(self.link(TEMP_HEAD));
            }
        }
        if self.selector < NO_PRINT {
            // The text went to a file, so there is nothing to stop for.
            self.print_ln();
            self.selector = old_setting;
            return Ok(());
        }
        if self.interaction < ERROR_STOP_MODE {
            self.help(&[]);
            self.error_count -= 1;
        } else if self.tracing_online() > 0 {
            self.help(&[
                "This isn't an error message; I'm just \\showing something.",
                "Type `I\\show...' to show more (e.g., \\show\\cs,",
                "\\showthe\\count10, \\showbox255, \\showlists).",
            ]);
        } else {
            self.help(&[
                "This isn't an error message; I'm just \\showing something.",
                "Type `I\\show...' to show more (e.g., \\show\\cs,",
                "\\showthe\\count10, \\showbox255, \\showlists).",
                "And type `I\\tracingonline=1\\show...' to show boxes and",
                "lists on your terminal as well as in the transcript file.",
            ]);
        }
        self.error()
    }

    /// `\showstream`: the text of a `\show` command goes to an open file.
    fn select_show_stream(&mut self) {
        let stream = self.show_stream();
        if (0..16).contains(&stream) && self.write_open[stream as usize] {
            self.selector = stream;
        }
    }

    /// 1298: completes a potentially long `\show` command.
    fn finish_show(&mut self) {
        self.end_diagnostic(true);
        self.print_err("OK");
        if self.selector == TERM_AND_LOG && self.tracing_online() <= 0 {
            self.selector = TERM_ONLY;
            self.print_s(" (see the transcript file)");
            self.selector = TERM_AND_LOG;
        }
    }
}
