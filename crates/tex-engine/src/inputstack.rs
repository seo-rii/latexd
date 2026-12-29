//! The input stack: which file line or token list is being read, and how errors
//! show it (parts 22 and 23 of the book).

use crate::constants::*;
use crate::extcodes::*;
use crate::state::*;

/// Depth limits. The containers grow, but a macro that calls itself without end
/// must stop with an error instead of using up the memory of the machine. The
/// values are those of common TeX installations.
const STACK_SIZE: i32 = 10_000;
const MAX_IN_OPEN: i32 = 127;

/// Larger than any number of characters printed for one context line (316).
const NO_TRICK_COUNT: i32 = 1_000_000;

impl Engine {
    /// 311
    pub fn show_context(&mut self) {
        // The current level is part of the stack while this procedure runs; here
        // `top` stands for `input_stack[input_ptr]`.
        let input_ptr = self.input_stack.len() as i32;
        let top = self.cur_input;
        let error_line = self.config.error_line.max(1) as usize;
        if self.trick_buf.len() < error_line {
            self.trick_buf.resize(error_line, 0);
        }
        self.base_ptr = input_ptr;
        let mut nn = -1;
        let mut bottom_line = false;
        loop {
            self.cur_input = if self.base_ptr == input_ptr {
                top
            } else {
                self.input_stack[self.base_ptr as usize]
            };
            if self.cur_input.state != TOKEN_LIST
                && (self.cur_input.name > SCANNED_TEXT_NAME || self.base_ptr == 0)
            {
                bottom_line = true;
            }
            if self.base_ptr == input_ptr || bottom_line || nn < self.error_context_lines() {
                // 312
                if self.base_ptr == input_ptr
                    || self.cur_input.state != TOKEN_LIST
                    || self.cur_input.index != BACKED_UP
                    || self.cur_input.loc != NULL
                {
                    self.display_current_context();
                    nn += 1;
                }
            } else if nn == self.error_context_lines() {
                self.print_nl("...");
                nn += 1;
            }
            if bottom_line || self.base_ptr == 0 {
                break;
            }
            self.base_ptr -= 1;
        }
        self.cur_input = top;
    }

    /// 312
    fn display_current_context(&mut self) {
        self.tally = 0;
        let old_setting = self.selector;
        let l;
        if self.cur_input.state != TOKEN_LIST {
            // 313
            if self.cur_input.name <= 17 {
                if self.cur_input.name == 0 {
                    if self.base_ptr == 0 {
                        self.print_nl("<*>");
                    } else {
                        self.print_nl("<insert> ");
                    }
                } else {
                    self.print_nl("<read ");
                    if self.cur_input.name == 17 {
                        self.print_char(i32::from(b'*'));
                    } else {
                        self.print_int(self.cur_input.name - 1);
                    }
                    self.print_char(i32::from(b'>'));
                }
            } else {
                self.print_nl("l.");
                let line = self.line_of_level(self.cur_input.index as usize);
                self.print_line_in_context(line);
            }
            self.print_char(i32::from(b' '));
            // 318
            l = self.begin_pseudoprint();
            let InState {
                start, loc, limit, ..
            } = self.cur_input;
            let end_line_char = self.end_line_char();
            let last = match end_line_char {
                0x80..0x100 if self.unicode => limit - 1,
                _ => limit,
            };
            let j = if (0..self.buffer.len() as i32).contains(&last)
                && self.buffer_character(last).0 == end_line_char
            {
                last
            } else {
                limit + 1
            };
            if j > 0 {
                let mut i = start;
                while i < j {
                    if i == loc {
                        self.note_first_count();
                    }
                    let (c, next) = self.buffer_character(i);
                    self.print_character(c);
                    i = next;
                }
            }
        } else {
            self.print_type_of_token_list();
            // 319
            l = self.begin_pseudoprint();
            let InState {
                index, start, loc, ..
            } = self.cur_input;
            if index < MACRO {
                self.show_token_list(start, loc, 100_000);
            } else {
                self.show_token_list(self.link(start), loc, 100_000);
            }
        }
        self.selector = old_setting;
        self.print_pseudoprinted_lines(l);
    }

    /// 314
    fn print_type_of_token_list(&mut self) {
        let text = match self.cur_input.index {
            PARAMETER => "<argument> ",
            U_TEMPLATE | V_TEMPLATE => "<template> ",
            BACKED_UP | INTER_CHAR_BACKUP => {
                if self.cur_input.loc == NULL {
                    "<recently read> "
                } else {
                    "<to be read again> "
                }
            }
            INSERTED => "<inserted text> ",
            MACRO => {
                self.print_ln();
                self.print_cs(self.cur_input.name);
                return;
            }
            OUTPUT_TEXT => "<output> ",
            EVERY_PAR_TEXT => "<everypar> ",
            EVERY_MATH_TEXT => "<everymath> ",
            EVERY_DISPLAY_TEXT => "<everydisplay> ",
            EVERY_HBOX_TEXT => "<everyhbox> ",
            EVERY_VBOX_TEXT => "<everyvbox> ",
            EVERY_JOB_TEXT => "<everyjob> ",
            EVERY_CR_TEXT => "<everycr> ",
            MARK_TEXT => "<mark> ",
            WRITE_TEXT => "<write> ",
            EVERY_EOF_TEXT => "<everyeof> ",
            INTER_CHAR_TEXT => "<XeTeXinterchartoks> ",
            _ => "?",
        };
        self.print_nl(text);
    }

    /// 316: returns the length `l` of the description printed so far.
    fn begin_pseudoprint(&mut self) -> i32 {
        let l = self.tally;
        self.tally = 0;
        self.selector = PSEUDO;
        self.trick_count = NO_TRICK_COUNT;
        l
    }

    /// 316: `set_trick_count`. The next printed character is the first one of line 2.
    fn note_first_count(&mut self) {
        let (error_line, half_error_line) = (self.config.error_line, self.config.half_error_line);
        self.first_count = self.tally;
        self.trick_count = (self.tally + 1 + error_line - half_error_line).max(error_line);
    }

    /// 317
    fn print_pseudoprinted_lines(&mut self, l: i32) {
        let (error_line, half_error_line) = (self.config.error_line, self.config.half_error_line);
        if self.trick_count == NO_TRICK_COUNT {
            self.note_first_count();
        }
        let first_count = self.first_count;
        let m = if self.tally < self.trick_count {
            self.tally - first_count
        } else {
            self.trick_count - first_count
        };
        let (p, n);
        if l + first_count <= half_error_line {
            p = 0;
            n = l + first_count;
        } else {
            self.print_s("...");
            p = l + first_count - half_error_line + 3;
            n = half_error_line;
        }
        for q in p..first_count {
            self.print_char(self.trick_char(q));
        }
        self.print_ln();
        for _ in 0..n {
            self.print_char(i32::from(b' '));
        }
        let p = if m + n <= error_line {
            first_count + m
        } else {
            first_count + (error_line - n - 3)
        };
        for q in first_count..p {
            self.print_char(self.trick_char(q));
        }
        if m + n > error_line {
            self.print_s("...");
        }
    }

    fn trick_char(&self, q: i32) -> i32 {
        i32::from(self.trick_buf[(q % self.config.error_line.max(1)) as usize])
    }

    /// 321: `push_input`
    #[inline(always)]
    fn push_input(&mut self) -> R {
        let input_ptr = self.input_stack.len() as i32;
        if input_ptr > self.max_in_stack {
            self.max_in_stack = input_ptr;
            if input_ptr == STACK_SIZE {
                return self.overflow("input stack size", STACK_SIZE);
            }
        }
        self.input_stack.push(self.cur_input);
        Ok(())
    }

    /// 322: `pop_input`
    #[inline(always)]
    fn pop_input(&mut self) {
        if let Some(input) = self.input_stack.pop() {
            self.cur_input = input;
        }
    }

    /// `begin_token_list` for `t < macro`: the list has no reference count.
    #[inline(always)]
    pub fn begin_simple_token_list(&mut self, p: i32, t: i32) -> R {
        self.push_input()?;
        self.cur_input.state = TOKEN_LIST;
        self.cur_input.start = p;
        self.cur_input.index = t;
        self.cur_input.loc = p;
        Ok(())
    }

    /// 323
    pub fn begin_token_list(&mut self, p: i32, t: i32) -> R {
        self.push_input()?;
        self.cur_input.state = TOKEN_LIST;
        self.cur_input.start = p;
        self.cur_input.index = t;
        if t >= MACRO {
            self.add_token_ref(p);
            if t == MACRO {
                self.cur_input.limit = self.param_stack.len() as i32;
            } else {
                self.cur_input.loc = self.link(p);
                if self.tracing_macros() > 1 {
                    self.trace_token_list(p, t);
                }
            }
        } else {
            self.cur_input.loc = p;
        }
        Ok(())
    }

    /// 323
    fn trace_token_list(&mut self, p: i32, t: i32) {
        self.begin_diagnostic();
        self.print_nl("");
        match t {
            MARK_TEXT => self.print_esc("mark"),
            WRITE_TEXT => self.print_esc("write"),
            INTER_CHAR_TEXT => self.print_esc("XeTeXinterchartoks"),
            _ => {
                let loc = match t {
                    OUTPUT_TEXT => OUTPUT_ROUTINE_LOC,
                    EVERY_PAR_TEXT => EVERY_PAR_LOC,
                    EVERY_MATH_TEXT => EVERY_MATH_LOC,
                    EVERY_DISPLAY_TEXT => EVERY_DISPLAY_LOC,
                    EVERY_HBOX_TEXT => EVERY_HBOX_LOC,
                    EVERY_VBOX_TEXT => EVERY_VBOX_LOC,
                    EVERY_JOB_TEXT => EVERY_JOB_LOC,
                    EVERY_EOF_TEXT => EVERY_EOF_LOC,
                    _ => EVERY_CR_LOC,
                };
                self.print_cmd_chr(ASSIGN_TOKS, loc);
            }
        }
        self.print_s("->");
        self.token_show(p);
        self.end_diagnostic(false);
    }

    /// 323: `back_list`
    #[inline]
    pub fn back_list(&mut self, p: i32) -> R {
        self.begin_simple_token_list(p, BACKED_UP)
    }

    /// 323: `ins_list`
    #[inline]
    pub fn ins_list(&mut self, p: i32) -> R {
        self.begin_simple_token_list(p, INSERTED)
    }

    /// 324
    pub fn end_token_list(&mut self) -> R {
        let InState {
            index,
            start,
            limit,
            ..
        } = self.cur_input;
        if index >= BACKED_UP || index == INTER_CHAR_BACKUP {
            if index <= INSERTED {
                self.flush_list(start);
            } else {
                self.delete_token_ref(start);
                if index == MACRO {
                    while self.param_stack.len() as i32 > limit {
                        if let Some(p) = self.param_stack.pop() {
                            self.flush_list(p);
                        }
                    }
                }
            }
        } else if index == U_TEMPLATE {
            if self.align_state > 500_000 {
                self.align_state = 0;
            } else {
                return self.fatal_error("(interwoven alignment preambles are not allowed)");
            }
        }
        self.pop_input();
        Ok(())
    }

    /// 325, 390: leaves token lists that have been read completely, so that the
    /// stack does not grow without need.
    #[inline(always)]
    pub fn drop_finished_token_lists(&mut self) -> R {
        while self.cur_input.state == TOKEN_LIST
            && self.cur_input.loc == NULL
            && self.cur_input.index != V_TEMPLATE
        {
            self.end_token_list()?;
        }
        Ok(())
    }

    /// 325. The token gets the origin `cur_org`.
    pub fn back_input(&mut self) -> R {
        self.drop_finished_token_lists()?;
        let p = self.get_avail();
        self.set_info(p, self.cur_tok);
        self.set_origin(p, self.cur_org);
        if self.cur_tok < RIGHT_BRACE_LIMIT {
            if self.cur_tok < LEFT_BRACE_LIMIT {
                self.align_state -= 1;
            } else {
                self.align_state += 1;
            }
        }
        self.begin_simple_token_list(p, BACKED_UP)
    }

    /// Puts the current token in front of the list that `back_input` made last.
    pub(crate) fn prepend_token(&mut self) {
        let p = self.get_avail();
        self.set_info(p, self.cur_tok);
        self.set_origin(p, self.cur_org);
        self.set_link(p, self.cur_input.loc);
        self.cur_input.loc = p;
        self.cur_input.start = p;
        if self.cur_tok < LEFT_BRACE_LIMIT {
            self.align_state -= 1;
        } else if self.cur_tok < RIGHT_BRACE_LIMIT {
            self.align_state += 1;
        }
    }

    /// 327
    pub fn back_error(&mut self) -> R {
        self.ok_to_interrupt = false;
        self.back_input()?;
        self.ok_to_interrupt = true;
        self.error()
    }

    /// 327
    pub fn ins_error(&mut self) -> R {
        self.ok_to_interrupt = false;
        self.back_input()?;
        self.cur_input.index = INSERTED;
        self.ok_to_interrupt = true;
        self.error()
    }

    /// 328
    pub fn begin_file_reading(&mut self) -> R {
        if self.in_open == MAX_IN_OPEN {
            return self.overflow("text input levels", MAX_IN_OPEN);
        }
        self.in_open += 1;
        self.push_input()?;
        let index = self.in_open as usize;
        if self.line_stack.len() <= index {
            self.line_stack.resize(index + 1, 0);
        }
        if self.line_org.len() <= index {
            self.line_org.resize(index + 1, 0);
        }
        if self.input_file.len() <= index {
            self.input_file.resize(index + 1, None);
        }
        self.note_level_start();
        self.line_stack[index] = self.line;
        self.line_org[index] = 0;
        self.cur_input.index = self.in_open;
        self.cur_input.start = self.first;
        self.cur_input.state = MID_LINE;
        self.cur_input.name = 0;
        Ok(())
    }

    /// 329
    pub fn end_file_reading(&mut self) {
        self.first = self.cur_input.start;
        let index = self.cur_input.index as usize;
        self.line = self.line_stack[index];
        if self.cur_input.name > 17 {
            self.input_file[index] = None;
        }
        self.pop_input();
        self.in_open -= 1;
    }

    /// 330
    pub fn clear_for_error_prompt(&mut self) {
        while self.cur_input.state != TOKEN_LIST
            && self.cur_input.name == 0
            && !self.input_stack.is_empty()
            && self.cur_input.loc > self.cur_input.limit
        {
            self.end_file_reading();
        }
        self.print_ln();
    }

    /// 331: everything up to the call of `init_terminal`. After that function has
    /// put the first line into the buffer, call `finish_first_line`.
    pub fn init_input_routines(&mut self) {
        self.input_stack.clear();
        self.max_in_stack = 0;
        self.in_open = 0;
        self.open_parens = 0;
        self.max_buf_stack = 0;
        self.param_stack.clear();
        self.max_param_stack = 0;
        self.buffer.fill(0);
        self.scanner_status = NORMAL;
        self.warning_index = NULL;
        self.first = 1;
        self.cur_input = InState {
            state: NEW_LINE,
            index: 0,
            start: 1,
            loc: 0,
            limit: 0,
            name: 0,
        };
        self.line = 0;
        self.force_eof = false;
        self.align_state = 1_000_000;
    }

    /// 331: the last line, after `init_terminal` has set `loc` and `last`.
    pub fn finish_first_line(&mut self) {
        self.cur_input.limit = self.last;
        self.first = self.last + 1;
    }
}
