//! Expansion of macros and of the other expandable commands (part 25 of the
//! book).

use crate::constants::*;
use crate::extcodes::*;
use crate::state::*;

/// Limit of the parameter stack, as in common TeX installations; see
/// `STACK_SIZE` in `inputstack.rs`.
const PARAM_SIZE: i32 = 20_000;

/// `expand` calls itself, for example for `\csname`. This stops before the native
/// stack is full; the engine must run on a thread with enough stack (see
/// `Engine::run`).
pub(crate) const EXPAND_DEPTH: i32 = 10_000;

/// How a parameter ended (section 389).
enum Arguments {
    /// All parameters were found; `link(r)` is the macro body and `n` the number
    /// of parameters.
    Complete { r: Ptr, n: usize },
    /// The call was given up after an error message.
    Aborted,
}

/// The characters of a control sequence name behind `buffer[first]`.
pub(crate) struct ScannedName {
    pub length: i32,
    /// Origin of its first character, 0 for an empty name.
    origin: u32,
}

/// Origins of the source tokens that match the beginning of a delimiter. The
/// book copies such tokens from the macro text when the match fails later (397);
/// the text is the same, but the origins must be those of the argument. For a
/// very long partial match the origins of the later tokens are given up.
struct MatchedOrigins {
    origins: [u32; Self::KEPT],
    count: usize,
}

impl MatchedOrigins {
    const KEPT: usize = 16;

    fn new() -> Self {
        Self {
            origins: [0; Self::KEPT],
            count: 0,
        }
    }

    #[inline]
    fn push(&mut self, origin: u32) {
        if let Some(slot) = self.origins.get_mut(self.count) {
            *slot = origin;
        }
        self.count += 1;
    }

    fn get(&self, k: usize) -> u32 {
        self.origins.get(k).copied().unwrap_or(0)
    }

    /// Forgets the first `k` tokens.
    fn drop_first(&mut self, k: usize) {
        self.count -= k.min(self.count);
        let k = k.min(Self::KEPT);
        self.origins.copy_within(k.., 0);
        self.origins[Self::KEPT - k..].fill(0);
    }
}

impl Engine {
    /// 371: `store_new_token`. Adds a token behind `p` and returns the new tail.
    #[inline(always)]
    pub fn store_token_after(&mut self, p: Ptr, token: i32, origin: u32) -> Ptr {
        let q = self.get_avail();
        self.set_link(p, q);
        self.set_info(q, token);
        self.set_origin(q, origin);
        q
    }

    /// Counts the calls that pdfTeX counts, those of `expand` and of expressions.
    #[inline(always)]
    pub(crate) fn enter_expansion(&mut self) -> R {
        self.expand_depth += 1;
        if self.expand_depth >= EXPAND_DEPTH {
            return self.overflow("expansion depth", EXPAND_DEPTH);
        }
        Ok(())
    }

    /// 366
    pub fn expand(&mut self) -> R {
        self.enter_expansion()?;
        let cv_backup = self.cur_val;
        let cvl_backup = self.cur_val_level;
        let radix_backup = self.radix;
        let co_backup = self.cur_order;
        let backup_backup = self.link(BACKUP_HEAD);
        if self.cur_cmd < CALL {
            self.expand_nonmacro()?;
        } else if self.cur_cmd < END_TEMPLATE {
            self.macro_call()?;
        } else {
            // 375
            self.cur_tok = CS_TOKEN_FLAG + FROZEN_ENDV;
            self.back_input()?;
        }
        self.cur_val = cv_backup;
        self.cur_val_level = cvl_backup;
        self.radix = radix_backup;
        self.cur_order = co_backup;
        self.set_link(BACKUP_HEAD, backup_backup);
        self.expand_depth -= 1;
        Ok(())
    }

    /// 367
    fn expand_nonmacro(&mut self) -> R {
        if self.tracing_commands() > 1 {
            self.show_cur_cmd_chr();
        }
        match self.cur_cmd {
            TOP_BOT_MARK => {
                // 386
                let mark = self.scan_current_mark()?;
                if mark != NULL {
                    self.begin_token_list(mark, MARK_TEXT)?;
                }
                Ok(())
            }
            EXPAND_AFTER if self.cur_chr == UNLESS_PREFIX_CODE => self.expand_unless(),
            EXPAND_AFTER => {
                // 368
                self.get_token()?;
                let (t, t_org) = (self.cur_tok, self.cur_org);
                self.get_token()?;
                if self.cur_cmd > MAX_COMMAND {
                    self.expand()?;
                } else {
                    self.back_input()?;
                }
                self.cur_tok = t;
                self.cur_org = t_org;
                self.back_input()
            }
            NO_EXPAND if self.cur_chr == PDF_PRIMITIVE_CODE => self.expand_primitive(),
            NO_EXPAND => {
                // 369
                let save_scanner_status = self.scanner_status;
                self.scanner_status = NORMAL;
                self.get_token()?;
                self.scanner_status = save_scanner_status;
                let t = self.cur_tok;
                self.back_input()?;
                if t >= CS_TOKEN_FLAG {
                    let p = self.get_avail();
                    self.set_info(p, CS_TOKEN_FLAG + FROZEN_DONT_EXPAND);
                    self.set_origin(p, self.cur_org);
                    self.set_link(p, self.cur_input.loc);
                    self.cur_input.start = p;
                    self.cur_input.loc = p;
                }
                Ok(())
            }
            #[cfg(feature = "luatex")]
            CS_NAME if self.cur_chr == 1 && self.config.program == crate::Program::LuaTex => {
                if let Some(cs) = self.last_named_cs {
                    self.cur_tok = cs + CS_TOKEN_FLAG;
                    self.back_input()?;
                }
                Ok(())
            }
            CS_NAME => self.manufacture_control_sequence(),
            CONVERT => self.conv_toks(),
            THE => self.ins_the_toks(),
            IF_TEST => self.conditional(),
            FI_OR_ELSE => self.skip_to_fi(),
            INPUT => {
                // 378
                if self.cur_chr == SCAN_TOKENS_CODE {
                    self.scan_tokens_as_file()
                } else if self.cur_chr > 0 {
                    self.force_eof = true;
                    Ok(())
                } else if self.name_in_progress {
                    self.insert_relax()
                } else {
                    self.start_input()
                }
            }
            _ => {
                // 370
                self.print_err("Undefined control sequence");
                self.help(&[
                    "The control sequence at the end of the top line",
                    "of your error message was never \\def'ed. If you have",
                    "misspelled it (e.g., `\\hobx'), type `I' and the correct",
                    "spelling (e.g., `I\\hbox'). Otherwise just continue,",
                    "and I'll forget about whatever was undefined.",
                ]);
                self.error()
            }
        }
    }

    /// 510
    fn skip_to_fi(&mut self) -> R {
        if self.tracing_ifs() > 0 && self.tracing_commands() <= 1 {
            self.show_cur_cmd_chr();
        }
        if self.cur_chr > self.if_limit {
            if self.if_limit == IF_CODE {
                return self.insert_relax();
            }
            self.print_err("Extra ");
            self.print_cmd_chr(FI_OR_ELSE, self.cur_chr);
            self.help(&["I'm ignoring this; it doesn't match any \\if."]);
            return self.error();
        }
        while self.cur_chr != FI_CODE {
            self.pass_text()?;
        }
        self.pop_condition();
        Ok(())
    }

    /// `\unless`: reverses the test that follows.
    fn expand_unless(&mut self) -> R {
        self.get_token()?;
        if self.cur_cmd == IF_TEST && self.cur_chr != IF_CASE_CODE && self.cur_chr < UNLESS_CODE {
            self.cur_chr += UNLESS_CODE;
            if self.tracing_commands() > 1 {
                self.show_cur_cmd_chr();
            }
            return self.conditional();
        }
        self.print_err("You can't use `");
        self.print_esc("unless");
        self.print_s("' before `");
        self.print_cmd_chr(self.cur_cmd, self.cur_chr);
        self.print_char(i32::from(b'\''));
        self.help(&["Continue, and I'll forget that it ever happened."]);
        self.back_error()
    }

    /// `\pdfprimitive`: expands the primitive that has the name of the next token.
    /// A primitive that cannot be expanded is put back behind a mark, which
    /// `main_control` and the scanning of numbers understand. Anything else
    /// disappears.
    fn expand_primitive(&mut self) -> R {
        let save_scanner_status = self.scanner_status;
        self.scanner_status = NORMAL;
        self.get_token()?;
        self.scanner_status = save_scanner_status;
        let Some((cmd, chr)) = self.primitive_meaning(self.cur_cs) else {
            return Ok(());
        };
        if cmd > MAX_COMMAND {
            (self.cur_cmd, self.cur_chr) = (cmd, chr);
            return self.expand();
        }
        self.back_input()?;
        self.cur_tok = CS_TOKEN_FLAG + FROZEN_PRIMITIVE;
        self.prepend_token();
        Ok(())
    }

    /// Reads the token behind the mark that `\pdfprimitive` left, and gives it the
    /// meaning of the primitive. False if there is no such primitive.
    pub(crate) fn get_marked_primitive(&mut self) -> R<bool> {
        self.get_token()?;
        let meaning = self.primitive_meaning(self.cur_cs);
        if let Some((cmd, chr)) = meaning {
            (self.cur_cmd, self.cur_chr) = (cmd, chr);
        }
        Ok(meaning.is_some())
    }

    /// 372: scans the characters up to `\endcsname` and puts them into the buffer
    /// from `first` on.
    pub(crate) fn scan_control_sequence_name(&mut self) -> R<ScannedName> {
        let mut origin = 0;
        let r = self.get_avail();
        let mut p = r;
        self.in_csname += 1;
        loop {
            self.get_x_token()?;
            if self.cur_cs != 0 {
                break;
            }
            if origin == 0 {
                origin = self.cur_org;
            }
            p = self.store_token_after(p, self.cur_tok, self.cur_org);
        }
        if self.cur_cmd != END_CS_NAME {
            // 373
            self.print_err("Missing ");
            self.print_esc("endcsname");
            self.print_s(" inserted");
            self.help(&[
                "The control sequence marked <to be read again> should",
                "not appear between \\csname and \\endcsname.",
            ]);
            self.back_error()?;
        }
        self.in_csname -= 1;
        // 374
        let first = self.first;
        let mut j = first;
        let mut p = self.link(r);
        while p != NULL {
            if j >= self.max_buf_stack {
                self.max_buf_stack = j + 1;
            }
            j += self.put_character(j, self.info(p) & CHAR_MASK);
            p = self.link(p);
        }
        self.flush_list(r);
        Ok(ScannedName {
            length: j - first,
            origin,
        })
    }

    /// 374: the control sequence whose name has `length` characters behind
    /// `buffer[first]`.
    pub(crate) fn find_control_sequence(&mut self, length: i32) -> Ptr {
        match length {
            0 => NULL_CS,
            1 => SINGLE_BASE + i32::from(self.buffer[self.first as usize]),
            2 if self.unicode && self.buffer_character(self.first).0 >= 0x80 => {
                let c = self.buffer_character(self.first).0;
                self.single_control_sequence(c)
            }
            _ => self.id_lookup(self.first, length),
        }
    }

    /// 372
    fn manufacture_control_sequence(&mut self) -> R {
        let name = self.scan_control_sequence_name()?;
        self.no_new_control_sequence = false;
        self.cur_cs = self.find_control_sequence(name.length);
        #[cfg(feature = "luatex")]
        if self.config.program == crate::Program::LuaTex {
            self.last_named_cs = Some(self.cur_cs);
        }
        self.no_new_control_sequence = true;
        if self.eq_type(self.cur_cs) == UNDEFINED_CS {
            self.eq_define(self.cur_cs, RELAX, NO_CHAR)?;
        }
        self.cur_tok = self.cur_cs + CS_TOKEN_FLAG;
        // The new token comes from the place where its name begins.
        if name.origin != 0 {
            self.cur_org = name.origin;
        }
        self.back_input()
    }

    /// 379
    pub fn insert_relax(&mut self) -> R {
        // `\if\expanded{\else` comes here again and again.
        self.poll()?;
        self.cur_tok = CS_TOKEN_FLAG + self.cur_cs;
        self.back_input()?;
        self.cur_tok = CS_TOKEN_FLAG + FROZEN_RELAX;
        self.back_input()?;
        self.cur_input.index = INSERTED;
        Ok(())
    }

    /// 380
    pub fn get_x_token(&mut self) -> R {
        loop {
            self.get_next()?;
            if self.cur_cmd <= MAX_COMMAND {
                break;
            }
            if self.cur_cmd >= CALL {
                if self.cur_cmd < END_TEMPLATE {
                    self.macro_call()?;
                } else {
                    self.cur_cs = FROZEN_ENDV;
                    self.cur_cmd = ENDV;
                    break;
                }
            } else {
                self.expand()?;
            }
        }
        self.cur_tok = self.packed_token();
        Ok(())
    }

    /// `\protected` macros have a mark in front of their parameter text.
    #[inline]
    pub(crate) fn is_protected_macro(&self, cmd: i32, chr: i32) -> bool {
        (CALL..END_TEMPLATE).contains(&cmd) && self.info(self.link(chr)) == PROTECTED_TOKEN
    }

    /// Like `get_x_token`, but `\protected` macros are not expanded. That happens
    /// where an alignment looks for `\noalign` and `\omit`.
    pub(crate) fn get_x_or_protected_token(&mut self) -> R {
        loop {
            self.get_next()?;
            if self.cur_cmd <= MAX_COMMAND || self.is_protected_macro(self.cur_cmd, self.cur_chr) {
                break;
            }
            if self.cur_cmd < END_TEMPLATE {
                self.expand()?;
            } else {
                self.cur_cs = FROZEN_ENDV;
                self.cur_cmd = ENDV;
                break;
            }
        }
        self.cur_tok = self.packed_token();
        Ok(())
    }

    /// 381
    pub fn x_token(&mut self) -> R {
        while self.cur_cmd > MAX_COMMAND {
            self.expand()?;
            self.get_next()?;
        }
        self.cur_tok = self.packed_token();
        Ok(())
    }

    /// 389
    pub fn macro_call(&mut self) -> R {
        let save_scanner_status = self.scanner_status;
        let save_warning_index = self.warning_index;
        self.warning_index = self.cur_cs;
        let ref_count = self.cur_chr;
        let mut r = self.link(ref_count);
        if self.info(r) == PROTECTED_TOKEN {
            r = self.link(r);
        }
        if self.tracing_macros() > 0 {
            self.trace_macro_call(ref_count)?;
        }
        let arguments = if self.info(r) == END_MATCH_TOKEN {
            Arguments::Complete { r, n: 0 }
        } else {
            self.scan_arguments(r)?
        };
        if let Arguments::Complete { r, n } = arguments {
            // An endless macro may never come back to `main_control`.
            self.poll()?;
            // 390
            self.drop_finished_token_lists()?;
            self.begin_token_list(ref_count, MACRO)?;
            self.cur_input.name = self.warning_index;
            self.cur_input.loc = self.link(r);
            if n > 0 {
                let param_ptr = (self.param_stack.len() + n) as i32;
                if param_ptr > self.max_param_stack {
                    self.max_param_stack = param_ptr;
                    if param_ptr > PARAM_SIZE {
                        return self.overflow("parameter stack size", PARAM_SIZE);
                    }
                }
                self.param_stack.extend_from_slice(&self.pstack[..n]);
            }
        }
        self.scanner_status = save_scanner_status;
        self.warning_index = save_warning_index;
        Ok(())
    }

    /// 391: scans the parameters into `pstack`; `r` is the first token of the
    /// parameter text.
    fn scan_arguments(&mut self, mut r: Ptr) -> R<Arguments> {
        self.scanner_status = MATCHING;
        let mut unbalance = 0;
        self.long_state = self.eq_type(self.cur_cs);
        if self.long_state >= OUTER_CALL {
            self.long_state -= 2;
        }
        let mut n = 0;
        let mut p = NULL;
        let mut m = 0;
        let mut rbrace_ptr = NULL;
        let mut match_chr = 0;
        loop {
            self.set_link(TEMP_HEAD, NULL);
            let s;
            let mut matched = MatchedOrigins::new();
            let info_r = self.info(r);
            if !(MATCH_TOKEN..END_MATCH_TOKEN).contains(&info_r) {
                s = NULL;
            } else {
                match_chr = info_r - MATCH_TOKEN;
                s = self.link(r);
                r = s;
                p = TEMP_HEAD;
                m = 0;
            }
            // 392
            'next_token: loop {
                self.get_token()?;
                if self.cur_tok == self.info(r) {
                    // 394
                    r = self.link(r);
                    if (MATCH_TOKEN..=END_MATCH_TOKEN).contains(&self.info(r)) {
                        if self.cur_tok < LEFT_BRACE_LIMIT {
                            self.align_state -= 1;
                        }
                        break 'next_token;
                    }
                    matched.push(self.cur_org);
                    continue 'next_token;
                }
                if s != r {
                    if s == NULL {
                        return self.improper_use();
                    }
                    // 397
                    let mut t = s;
                    let mut contributed = 0;
                    while t != r {
                        p = self.store_token_after(p, self.info(t), matched.get(contributed));
                        contributed += 1;
                        m += 1;
                        let mut u = self.link(t);
                        let mut v = s;
                        loop {
                            if u == r {
                                if self.cur_tok != self.info(v) {
                                    break;
                                }
                                r = self.link(v);
                                matched.drop_first(contributed);
                                matched.push(self.cur_org);
                                continue 'next_token;
                            }
                            if self.info(u) != self.info(v) {
                                break;
                            }
                            u = self.link(u);
                            v = self.link(v);
                        }
                        t = self.link(t);
                    }
                    r = s;
                    matched.drop_first(contributed);
                }
                if self.cur_tok == self.par_token && self.long_state != LONG_CALL {
                    return self.runaway_argument(n, unbalance);
                }
                if self.cur_tok < RIGHT_BRACE_LIMIT {
                    if self.cur_tok < LEFT_BRACE_LIMIT {
                        // 399
                        unbalance = 1;
                        loop {
                            p = self.store_token_after(p, self.cur_tok, self.cur_org);
                            self.get_token()?;
                            if self.cur_tok == self.par_token && self.long_state != LONG_CALL {
                                return self.runaway_argument(n, unbalance);
                            }
                            if self.cur_tok < RIGHT_BRACE_LIMIT {
                                if self.cur_tok < LEFT_BRACE_LIMIT {
                                    unbalance += 1;
                                } else {
                                    unbalance -= 1;
                                    if unbalance == 0 {
                                        break;
                                    }
                                }
                            }
                        }
                        rbrace_ptr = p;
                        p = self.store_token_after(p, self.cur_tok, self.cur_org);
                    } else {
                        self.extra_right_brace_in_argument()?;
                        continue 'next_token;
                    }
                } else {
                    // 393
                    if self.cur_tok == SPACE_TOKEN
                        && (MATCH_TOKEN..=END_MATCH_TOKEN).contains(&self.info(r))
                    {
                        continue 'next_token;
                    }
                    p = self.store_token_after(p, self.cur_tok, self.cur_org);
                }
                m += 1;
                if (MATCH_TOKEN..=END_MATCH_TOKEN).contains(&self.info(r)) {
                    break 'next_token;
                }
            }
            // `found:` in the book
            if s != NULL {
                // 400
                let argument;
                if m == 1 && self.info(p) < RIGHT_BRACE_LIMIT {
                    self.set_link(rbrace_ptr, NULL);
                    self.free_avail(p);
                    p = self.link(TEMP_HEAD);
                    argument = self.link(p);
                    self.free_avail(p);
                } else {
                    argument = self.link(TEMP_HEAD);
                }
                self.pstack[n] = argument;
                n += 1;
                if self.tracing_macros() > 0 && !self.omits_arguments() {
                    self.begin_diagnostic();
                    self.print_nl("");
                    self.print_character(match_chr);
                    self.print_int(n as i32);
                    self.print_s("<-");
                    self.show_token_list(argument, NULL, 1000);
                    self.end_diagnostic(false);
                }
            }
            if self.info(r) == END_MATCH_TOKEN {
                return Ok(Arguments::Complete { r, n });
            }
        }
    }

    /// 395
    fn extra_right_brace_in_argument(&mut self) -> R {
        self.back_input()?;
        self.print_err("Argument of ");
        self.sprint_cs(self.warning_index);
        self.print_s(" has an extra }");
        self.help(&[
            "I've run across a `}' that doesn't seem to match anything.",
            "For example, `\\def\\a#1{...}' and `\\a}' would produce",
            "this error. If you simply proceed now, the `\\par' that",
            "I've just inserted will cause me to report a runaway",
            "argument that might be the root of the problem. But if",
            "your `}' was spurious, just type `2' and it will go away.",
        ]);
        self.align_state += 1;
        self.long_state = CALL;
        self.cur_tok = self.par_token;
        self.ins_error()
    }

    /// 396
    fn runaway_argument(&mut self, n: usize, unbalance: i32) -> R<Arguments> {
        if self.long_state == CALL {
            self.runaway();
            self.print_err("Paragraph ended before ");
            self.sprint_cs(self.warning_index);
            self.print_s(" was complete");
            self.help(&[
                "I suspect you've forgotten a `}', causing me to apply this",
                "control sequence to too much text. How can we recover?",
                "My plan is to forget the whole thing and hope for the best.",
            ]);
            self.back_error()?;
        }
        self.pstack[n] = self.link(TEMP_HEAD);
        self.align_state -= unbalance;
        for m in 0..=n {
            self.flush_list(self.pstack[m]);
        }
        Ok(Arguments::Aborted)
    }

    /// 398
    fn improper_use(&mut self) -> R<Arguments> {
        self.print_err("Use of ");
        self.sprint_cs(self.warning_index);
        self.print_s(" doesn't match its definition");
        self.help(&[
            "If you say, e.g., `\\def\\a1{...}', then you must always",
            "put `1' after `\\a', since control sequence names are",
            "made up of letters only. The macro here has not been",
            "followed by the required stuff, so I'm ignoring it.",
        ]);
        self.error()?;
        Ok(Arguments::Aborted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matched_origins_shift() {
        let mut matched = MatchedOrigins::new();
        for origin in 1..=20 {
            matched.push(origin);
        }
        assert_eq!(
            (matched.get(0), matched.get(15), matched.get(16)),
            (1, 16, 0)
        );
        matched.drop_first(3);
        assert_eq!(
            (matched.get(0), matched.get(12), matched.get(13)),
            (4, 16, 0)
        );
        assert_eq!(matched.count, 17);
        matched.drop_first(17);
        matched.push(5);
        assert_eq!((matched.get(0), matched.get(1), matched.count), (5, 0, 1));
    }
}
