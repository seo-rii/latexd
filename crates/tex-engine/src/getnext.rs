//! Reading the next token from a file line or from a token list (part 24 of the
//! book). Source origins of tokens start here.

use crate::constants::*;
use crate::encoding::encode;
use crate::files::LineSource;
use crate::state::*;

const SPACE: i32 = b' ' as i32;

/// 352: `is_hex` and the value of the digit.
#[inline]
fn hex_value(c: i32) -> Option<i32> {
    const DIGIT_0: i32 = b'0' as i32;
    const DIGIT_9: i32 = b'9' as i32;
    const LETTER_A: i32 = b'a' as i32;
    const LETTER_F: i32 = b'f' as i32;
    match c {
        DIGIT_0..=DIGIT_9 => Some(c - DIGIT_0),
        LETTER_A..=LETTER_F => Some(c - LETTER_A + 10),
        _ => None,
    }
}

/// 360
fn end_line_char_inactive(end_line_char: i32) -> bool {
    !(0..=255).contains(&end_line_char)
}

impl Engine {
    /// 336
    #[cold]
    pub fn check_outer_validity(&mut self) -> R {
        if self.scanner_status != NORMAL {
            self.deletions_allowed = false;
            // 337
            if self.cur_cs != 0 {
                if self.cur_input.state == TOKEN_LIST
                    || self.cur_input.name < 1
                    || self.cur_input.name > 17
                {
                    let p = self.get_avail();
                    self.set_info(p, CS_TOKEN_FLAG + self.cur_cs);
                    self.set_origin(p, self.cur_org);
                    self.back_list(p)?;
                }
                self.cur_cmd = SPACER;
                self.cur_chr = SPACE;
            }
            if self.scanner_status > SKIPPING {
                self.report_runaway_subfile()?;
            } else {
                self.print_err("Incomplete ");
                self.print_cmd_chr(IF_TEST, self.cur_if);
                self.print_s("; all text was ignored after line ");
                self.print_line(self.skip_line);
                self.help(&[
                    "A forbidden control sequence occurred in skipped text.",
                    "This kind of error happens when you say `\\if...' and forget",
                    "the matching `\\fi'. I've inserted a `\\fi'; this might work.",
                ]);
                if self.cur_cs != 0 {
                    self.cur_cs = 0;
                } else if let Some(line) = self.help_line.first_mut() {
                    // `help_line[2]` in the book, whose array is in reverse order.
                    *line = "The file ended while I was skipping conditional text.";
                }
                self.cur_tok = CS_TOKEN_FLAG + FROZEN_FI;
                self.ins_error()?;
            }
            self.deletions_allowed = true;
        }
        Ok(())
    }

    /// 338
    fn report_runaway_subfile(&mut self) -> R {
        self.runaway();
        if self.cur_cs == 0 {
            self.print_err("File ended");
        } else {
            self.cur_cs = 0;
            self.print_err("Forbidden control sequence found");
        }
        self.print_s(" while scanning ");
        // 339
        const RIGHT_BRACE_CHAR: i32 = RIGHT_BRACE_TOKEN + b'}' as i32;
        let mut p = self.get_avail();
        self.set_origin(p, self.cur_org);
        match self.scanner_status {
            DEFINING => {
                self.print_s("definition");
                self.set_info(p, RIGHT_BRACE_CHAR);
            }
            MATCHING => {
                self.print_s("use");
                self.set_info(p, self.par_token);
                self.long_state = OUTER_CALL;
            }
            ALIGNING => {
                self.print_s("preamble");
                self.set_info(p, RIGHT_BRACE_CHAR);
                let q = p;
                p = self.get_avail();
                self.set_origin(p, self.cur_org);
                self.set_link(p, q);
                self.set_info(p, CS_TOKEN_FLAG + FROZEN_CR);
                self.align_state = -1_000_000;
            }
            _ => {
                self.print_s("text");
                self.set_info(p, RIGHT_BRACE_CHAR);
            }
        }
        self.ins_list(p)?;
        self.print_s(" of ");
        self.sprint_cs(self.warning_index);
        self.help(&[
            "I suspect you have forgotten a `}', causing me",
            "to read past where you wanted me to stop.",
            "I'll try to recover; but if the error is serious,",
            "you'd better type `E' or `X' now and fix your file.",
        ]);
        self.error()
    }

    /// 341
    pub fn get_next(&mut self) -> R {
        loop {
            self.cur_cs = 0;
            if self.cur_input.state == TOKEN_LIST {
                // 357
                let p = self.cur_input.loc;
                if p == NULL {
                    self.end_token_list()?;
                    continue;
                }
                let word = self.mem.get(p);
                self.cur_org = self.org.get(p);
                // `scan_toks` takes this back.
                self.use_line_digit(self.cur_org);
                self.cur_input.loc = word.rh();
                let t = word.lh();
                if t >= CS_TOKEN_FLAG {
                    if self.take_control_sequence(t - CS_TOKEN_FLAG) {
                        if self.cur_cmd == DONT_EXPAND {
                            // 358
                            let p = self.cur_input.loc;
                            self.cur_org = self.org.get(p);
                            self.cur_input.loc = NULL;
                            self.take_control_sequence(self.info(p) - CS_TOKEN_FLAG);
                            if self.cur_cmd > MAX_COMMAND {
                                self.cur_cmd = RELAX;
                                self.cur_chr = NO_EXPAND_FLAG;
                            }
                        } else {
                            self.check_outer_validity()?;
                        }
                    }
                } else {
                    self.cur_cmd = t >> CHAR_BITS;
                    self.cur_chr = t & CHAR_MASK;
                    match self.cur_cmd {
                        #[cfg(feature = "luatex")]
                        INVALID_CHAR if self.config.program == crate::Program::LuaTex => {
                            self.cur_cmd = CHAR_GIVEN;
                        }
                        LEFT_BRACE => self.align_state += 1,
                        RIGHT_BRACE => self.align_state -= 1,
                        OUT_PARAM => {
                            // 359
                            let k = self.cur_input.limit + self.cur_chr - 1;
                            let list = self.param_stack[k as usize];
                            self.begin_simple_token_list(list, PARAMETER)?;
                            continue;
                        }
                        _ => {}
                    }
                }
            } else if !self.get_next_from_line()? {
                continue;
            }
            // 342
            if self.cur_cmd <= CAR_RET && self.cur_cmd >= TAB_MARK && self.align_state == 0 {
                self.insert_v_template()?;
                continue;
            }
            return Ok(());
        }
    }

    /// Looks up the meaning of a control sequence; true if it needs one of the
    /// checks for `cur_cmd>=outer_call`.
    #[inline(always)]
    fn take_control_sequence(&mut self, cs: Ptr) -> bool {
        let entry = self.eqtb.get(cs);
        self.cur_cs = cs;
        self.cur_cmd = i32::from(entry.kind);
        self.cur_chr = entry.equiv;
        self.cur_cmd >= OUTER_CALL
    }

    /// 789
    fn insert_v_template(&mut self) -> R {
        if self.scanner_status == ALIGNING || self.cur_align == NULL {
            return self.fatal_error("(interwoven alignment preambles are not allowed)");
        }
        self.cur_cmd = self.extra_info(self.cur_align);
        self.set_extra_info(self.cur_align, self.cur_chr);
        if self.cur_cmd == OMIT {
            self.begin_token_list(OMIT_TEMPLATE, V_TEMPLATE)?;
        } else {
            self.begin_token_list(self.v_part(self.cur_align), V_TEMPLATE)?;
        }
        self.align_state = 1_000_000;
        Ok(())
    }

    /// 343: input from a file, the terminal or a `\read` line. False means
    /// `goto restart`.
    fn get_next_from_line(&mut self) -> R<bool> {
        'switch: loop {
            let InState { loc, limit, .. } = self.cur_input;
            if loc > limit {
                self.cur_input.state = NEW_LINE;
                // 360
                if self.cur_input.name > 17 {
                    if !self.next_line_of_file()? {
                        return Ok(false);
                    }
                } else {
                    if self.cur_input.name != 0 {
                        // A `\read` line has ended.
                        self.cur_cmd = 0;
                        self.cur_chr = 0;
                        self.cur_org = 0;
                        return Ok(true);
                    }
                    if !self.input_stack.is_empty() {
                        self.end_file_reading();
                        return Ok(false);
                    }
                    self.next_line_of_terminal()?;
                }
                continue 'switch;
            }
            let (mut c, next) = self.buffer_character(loc);
            self.cur_input.loc = next;
            let line_org = self.line_org[self.cur_input.index as usize];
            self.cur_org = if line_org == 0 {
                self.origin_in_scanned_text(loc)
            } else {
                line_org + (loc - self.cur_input.start) as u32
            };
            // The loop repeats (`goto reswitch`) only for characters in `^^` notation.
            loop {
                let cmd = self.cat_code(c);
                self.cur_cmd = cmd;
                self.cur_chr = c;
                // 344
                match cmd {
                    // 347
                    LETTER | OTHER_CHAR | MATH_SHIFT | TAB_MARK | MAC_PARAM | SUB_MARK => {
                        self.cur_input.state = MID_LINE;
                    }
                    // 345, 347, 349
                    SPACER => {
                        if self.cur_input.state != MID_LINE {
                            continue 'switch;
                        }
                        self.cur_input.state = SKIP_BLANKS;
                        self.cur_chr = SPACE;
                    }
                    ESCAPE => self.scan_control_sequence()?,
                    LEFT_BRACE => {
                        self.cur_input.state = MID_LINE;
                        self.align_state += 1;
                    }
                    RIGHT_BRACE => {
                        self.cur_input.state = MID_LINE;
                        self.align_state -= 1;
                    }
                    CAR_RET => {
                        self.cur_input.loc = self.cur_input.limit + 1;
                        match self.cur_input.state {
                            // 348
                            MID_LINE => {
                                self.cur_cmd = SPACER;
                                self.cur_chr = SPACE;
                            }
                            // 350
                            SKIP_BLANKS => continue 'switch,
                            // 351
                            _ => {
                                if self.take_control_sequence(self.par_loc) {
                                    self.check_outer_validity()?;
                                }
                            }
                        }
                    }
                    // 350
                    COMMENT => {
                        self.cur_input.loc = self.cur_input.limit + 1;
                        continue 'switch;
                    }
                    // 353
                    ACTIVE_CHAR => {
                        let cs = if c < 256 {
                            c + ACTIVE_BASE
                        } else {
                            self.active_control_sequence(c)
                        };
                        let outer = self.take_control_sequence(cs);
                        self.cur_input.state = MID_LINE;
                        if outer {
                            self.check_outer_validity()?;
                        }
                    }
                    // 352
                    SUP_MARK => {
                        let at = self.cur_input.loc;
                        if let Some((code, next)) = self.expanded_character(at, c) {
                            c = code;
                            self.cur_input.loc = next;
                            continue;
                        }
                        self.cur_input.state = MID_LINE;
                    }
                    // 345
                    IGNORE => continue 'switch,
                    // 346
                    _ => {
                        self.print_err("Text line contains an invalid character");
                        self.help(&[
                            "A funny symbol that I can't read has just been input.",
                            "Continue, and I'll forget that it ever happened.",
                        ]);
                        self.deletions_allowed = false;
                        self.error()?;
                        self.deletions_allowed = true;
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
        }
    }

    /// 352: if the characters from `at` on complete a code like `^^A` or `^^df` whose
    /// first mark `chr` is before them, returns the character and the place behind the
    /// code.
    ///
    /// XeTeX has longer codes: up to six marks and as many hexadecimal digits.
    #[inline]
    fn expanded_character(&self, at: i32, chr: i32) -> Option<(i32, i32)> {
        let limit = self.cur_input.limit;
        if at >= limit {
            return None;
        }
        let (second, behind) = self.buffer_character(at);
        if second != chr {
            return None;
        }
        if self.unicode && self.buffer_character(behind).0 == chr {
            let mut marks = 2;
            let mut digits = behind;
            while marks < 6 && digits <= limit {
                let (c, next) = self.buffer_character(digits);
                if c != chr {
                    break;
                }
                (marks, digits) = (marks + 1, next);
            }
            let places = digits..digits + marks;
            let code = places.end - 1 <= limit;
            let code = code.then(|| {
                places.clone().try_fold(0, |code, k| {
                    let digit = hex_value(i32::from(self.buffer[k as usize]))?;
                    Some(16 * code + digit)
                })
            });
            if let Some(code) = code.flatten() {
                return (code <= MAX_CHAR).then_some((code, places.end));
            }
        }
        let c = i32::from(self.buffer[behind as usize]);
        if behind > limit || c >= 0o200 {
            return None;
        }
        let next = behind + 1;
        if let Some(high) = hex_value(c)
            && next <= limit
            && let Some(low) = hex_value(i32::from(self.buffer[next as usize]))
        {
            return Some((16 * high + low, next + 1));
        }
        Some((if c < 0o100 { c + 0o100 } else { c - 0o100 }, next))
    }

    /// 354
    fn scan_control_sequence(&mut self) -> R {
        let loc = self.cur_input.loc;
        if loc > self.cur_input.limit {
            self.cur_cs = NULL_CS;
        } else {
            // The loop repeats (`goto start_cs`) after a `^^` code was reduced.
            loop {
                let limit = self.cur_input.limit;
                let (mut chr, mut k) = self.buffer_character(loc);
                let (first, first_end) = (chr, k);
                let mut cat = self.cat_code(chr);
                let mut at = loc;
                self.cur_input.state = if cat == LETTER || cat == SPACER {
                    SKIP_BLANKS
                } else {
                    MID_LINE
                };
                if cat == LETTER && k <= limit {
                    // 356
                    loop {
                        at = k;
                        (chr, k) = self.buffer_character(at);
                        cat = self.cat_code(chr);
                        if cat != LETTER || k > limit {
                            break;
                        }
                    }
                    if cat == SUP_MARK && self.reduce_expanded_code(at, k, chr) {
                        continue;
                    }
                    if cat != LETTER {
                        k = at;
                    }
                    if k > first_end {
                        self.cur_cs = self.id_lookup(loc, k - loc);
                        self.cur_input.loc = k;
                        break;
                    }
                } else if cat == SUP_MARK && self.reduce_expanded_code(at, k, chr) {
                    continue;
                }
                self.cur_cs = self.single_control_sequence(first);
                self.cur_input.loc = first_end;
                break;
            }
        }
        if self.take_control_sequence(self.cur_cs) {
            self.check_outer_validity()?;
        }
        Ok(())
    }

    /// 355: replaces a `^^` code whose first mark `chr` is in `buffer[at..k]` by the
    /// character it stands for. True if there was one.
    #[inline]
    fn reduce_expanded_code(&mut self, at: i32, k: i32, chr: i32) -> bool {
        let Some((code, end)) = self.expanded_character(k, chr) else {
            return false;
        };
        let limit = self.cur_input.limit;
        // The character never takes more bytes than its code.
        let next = at + self.put_character(at, code);
        self.buffer
            .copy_within(end as usize..limit as usize + 1, next as usize);
        let d = end - next;
        self.cur_input.limit = limit - d;
        self.first -= d;
        // The rest of the line moved: keep the origins of its characters right.
        let index = self.cur_input.index as usize;
        let line_org = &mut self.line_org[index];
        if *line_org != 0 {
            *line_org += d as u32;
        } else if let Some(Some(file)) = self.input_file.get_mut(index) {
            if let Some(line) = &mut file.converted {
                line.line_start += d as usize;
            }
        }
        true
    }

    /// Writes a character to `buffer[k]` and returns its length.
    pub fn put_character(&mut self, k: i32, c: i32) -> i32 {
        let mut bytes = [c as u8; 4];
        let length = match c {
            0x80.. if self.unicode => encode(c, &mut bytes),
            _ => 1,
        };
        let k = k as usize;
        if self.buffer.len() < k + 64 {
            self.buffer.resize(k + 256, 0);
        }
        self.buffer[k..k + length].copy_from_slice(&bytes[..length]);
        length as i32
    }

    /// `prompt_input` (71)
    fn ask_for_line(&mut self, prompt: &str) -> R {
        self.print_s(prompt);
        self.term_input()
    }

    /// 360, 362, 483: puts the end-of-line character behind the line that ends at
    /// `limit`, and prepares to read the line.
    pub fn enter_new_line(&mut self) {
        self.put_end_line_char();
        self.first = self.cur_input.limit + 1;
        self.cur_input.loc = self.cur_input.start;
    }

    /// The end-of-line character goes to `buffer[limit]`, if there is one.
    pub fn put_end_line_char(&mut self) {
        let end_line_char = self.end_line_char();
        self.cur_input.limit += if end_line_char_inactive(end_line_char) {
            -1
        } else {
            self.put_character(self.cur_input.limit, end_line_char) - 1
        };
    }

    /// 360: the part for the terminal.
    fn next_line_of_terminal(&mut self) -> R {
        if self.selector < LOG_ONLY {
            self.open_log_file()?;
        }
        if self.config.unattended && !self.has_closing_line && self.job_name != 0 {
            self.has_closing_line = true;
            self.print_err("The main file has no end");
            self.help(&["I shall pretend that it ends with the usual last line."]);
            self.error()?;
            self.first = self.cur_input.start;
            let line = self.config.closing_line.clone();
            self.term_in.push_front(line.into_bytes());
            self.term_input()?;
            self.cur_input.limit = self.last;
            self.enter_new_line();
            Ok(())
        } else if self.interaction > NONSTOP_MODE {
            if end_line_char_inactive(self.end_line_char()) {
                self.cur_input.limit += 1;
            }
            if self.cur_input.limit == self.cur_input.start {
                self.print_nl("(Please type a command or say `\\end')");
            }
            self.print_ln();
            self.first = self.cur_input.start;
            self.ask_for_line("*")?;
            self.cur_input.limit = self.last;
            self.enter_new_line();
            Ok(())
        } else {
            self.fatal_error("*** (job aborted, no legal \\end found)")
        }
    }

    /// 362: false means `goto restart`.
    fn next_line_of_file(&mut self) -> R<bool> {
        // Text inserted by Lua has no underlying file, final endline or everyeof.
        #[cfg(feature = "luatex")]
        if self.cur_input.name == crate::extcodes::SCANNED_TEXT_NAME
            && self.input_file[self.cur_input.index as usize].is_none()
        {
            self.force_eof = false;
            self.end_file_reading();
            return Ok(false);
        }
        self.line += 1;
        self.first = self.cur_input.start;
        if !self.force_eof {
            if self.input_ln(LineSource::Input(self.cur_input.index)) {
                self.firm_up_the_line()?;
            } else if self.insert_every_eof()? {
                return Ok(false);
            } else {
                self.force_eof = true;
            }
        }
        if self.force_eof {
            if self.tracing_nesting() > 0 {
                self.report_open_nesting();
            }
            let file = self.input_file[self.cur_input.index as usize].as_ref();
            let silent = file
                .and_then(|file| file.scanned.as_ref())
                .is_some_and(|text| !text.traced);
            if !silent {
                self.print_char(i32::from(b')'));
                self.open_parens -= 1;
            }
            self.force_eof = false;
            self.end_file_reading();
            self.check_outer_validity()?;
            return Ok(false);
        }
        self.enter_new_line();
        Ok(true)
    }

    /// 363
    pub fn firm_up_the_line(&mut self) -> R {
        self.cur_input.limit = self.last;
        if self.pausing() > 0 && self.interaction > NONSTOP_MODE {
            self.print_ln();
            let InState { start, limit, .. } = self.cur_input;
            self.print_buffer(start..limit);
            self.first = limit;
            self.ask_for_line("=>")?;
            if self.last > self.first {
                self.buffer
                    .copy_within(self.first as usize..self.last as usize, start as usize);
                self.cur_input.limit = start + self.last - self.first;
                // The new text does not come from the file.
                self.line_org[self.cur_input.index as usize] = 0;
            }
        }
        Ok(())
    }

    /// 365
    #[inline]
    pub fn get_token(&mut self) -> R {
        self.no_new_control_sequence = false;
        self.get_next()?;
        self.no_new_control_sequence = true;
        self.cur_tok = self.packed_token();
        Ok(())
    }

    /// 365, 380, 381: the value of `cur_tok` for `cur_cs`, `cur_cmd`, `cur_chr`.
    #[inline(always)]
    pub fn packed_token(&self) -> i32 {
        if self.cur_cs == 0 {
            #[cfg(feature = "luatex")]
            if self.cur_cmd == CHAR_GIVEN && self.config.program == crate::Program::LuaTex {
                return (INVALID_CHAR << CHAR_BITS) + self.cur_chr;
            }
            (self.cur_cmd << CHAR_BITS) + self.cur_chr
        } else {
            CS_TOKEN_FLAG + self.cur_cs
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An engine that is about to read `line` from a file; the origin of its first
    /// character is 100.
    fn reading(line: &[u8]) -> Box<Engine> {
        let mut e = Engine::blank(Config::default(), None);
        for c in 0..256 {
            let letter = (c as u8).is_ascii_alphabetic();
            e.set_equiv(CAT_CODE_BASE + c, if letter { LETTER } else { OTHER_CHAR });
            e.set_equiv(ACTIVE_BASE + c, 3000 + c);
            e.set_equiv(SINGLE_BASE + c, 2000 + c);
        }
        for (c, code) in [
            (b'\\', ESCAPE),
            (b'{', LEFT_BRACE),
            (b'}', RIGHT_BRACE),
            (b'^', SUP_MARK),
            (b' ', SPACER),
            (b'\r', CAR_RET),
            (b'%', COMMENT),
            (b'~', ACTIVE_CHAR),
        ] {
            e.set_equiv(CAT_CODE_BASE + i32::from(c), code);
        }
        e.align_state = 1_000_000;
        e.set_int_par(END_LINE_CHAR_CODE, 13);
        e.line_org[0] = 100;
        e.buffer[1..=line.len()].copy_from_slice(line);
        e.cur_input = InState {
            state: NEW_LINE,
            index: 0,
            start: 1,
            loc: 1,
            limit: 1 + line.len() as i32,
            name: 1,
        };
        e.enter_new_line();
        e
    }

    /// `(cmd, chr, cs, offset in the line)` of all tokens of the line.
    fn tokens(e: &mut Engine) -> Vec<(i32, i32, i32, i32)> {
        let mut out = Vec::new();
        loop {
            e.get_next().unwrap();
            if (e.cur_cmd, e.cur_chr, e.cur_cs) == (0, 0, 0) {
                return out;
            }
            let at = e.cur_org as i32 - 100;
            out.push((e.cur_cmd, e.cur_chr, e.cur_cs, at));
        }
    }

    #[test]
    fn characters_blanks_and_braces() {
        let mut e = reading(b"  a  1{%}");
        assert_eq!(
            tokens(&mut e),
            [
                (LETTER, 97, 0, 2),
                (SPACER, 32, 0, 3),
                (OTHER_CHAR, 49, 0, 5),
                (LEFT_BRACE, 123, 0, 6),
            ]
        );
        assert_eq!(e.align_state, 1_000_001);
    }

    #[test]
    fn line_end_is_a_space() {
        let mut e = reading(b"~");
        let cs = ACTIVE_BASE + 126;
        assert_eq!(
            tokens(&mut e),
            [(0, 3126, cs, 0), (SPACER, 32, 0, 1)],
            "active character, then the end of the line"
        );
    }

    #[test]
    fn caret_notation_keeps_origins() {
        // `^^5b` is `[`, `^^8` is `x`, `^^M` is a carriage return.
        let mut e = reading(b"^^5b^^8\\^^5bz\\~^^");
        assert_eq!(
            tokens(&mut e),
            [
                (OTHER_CHAR, 91, 0, 0),
                (LETTER, 120, 0, 4),
                (0, 2091, SINGLE_BASE + 91, 7),
                (LETTER, 122, 0, 12),
                (0, 2126, SINGLE_BASE + 126, 13),
                // `^^` before the end of the line makes `M` from the return.
                (LETTER, 77, 0, 15),
            ]
        );
    }

    #[test]
    fn token_lists_are_read_with_their_origins() {
        let mut e = reading(b"");
        let p = HI_BASE + 100;
        e.mem.set(p, Word::hh(p + 1, LETTER_TOKEN + 97));
        e.set_origin(p, 7);
        e.mem
            .set(p + 1, Word::hh(NULL, CS_TOKEN_FLAG + SINGLE_BASE + 98));
        e.input_stack.push(e.cur_input);
        e.cur_input = InState {
            state: TOKEN_LIST,
            index: PARAMETER,
            start: p,
            loc: p,
            ..InState::default()
        };
        e.get_next().unwrap();
        assert_eq!((e.cur_cmd, e.cur_chr, e.cur_org), (LETTER, 97, 7));
        assert_eq!(e.packed_token(), LETTER_TOKEN + 97);
        e.get_next().unwrap();
        assert_eq!((e.cur_chr, e.cur_org), (2098, 0));
        assert_eq!(e.packed_token(), CS_TOKEN_FLAG + SINGLE_BASE + 98);
        // The list ends; the line below it holds only the end-of-line character.
        e.par_loc = SINGLE_BASE + 1;
        e.get_next().unwrap();
        assert_eq!((e.cur_cs, e.input_stack.len()), (SINGLE_BASE + 1, 0));
    }
}
