//! Additions of e-TeX and pdfTeX to the handling of token lists: `\unexpanded`,
//! `\detokenize`, `\expanded`, `\scantokens`, `\readline`, `\partokenname` and
//! the display of the depth of macro calls.

use std::sync::Arc;

use crate::constants::*;
use crate::encoding::*;
use crate::extcodes::*;
use crate::host::{InFile, ScannedText};
use crate::state::*;
use crate::strings::EMPTY_STRING;

/// The characters of a token list, each with the origin of its token.
struct TokenText {
    chars: Vec<u8>,
    origins: Vec<u32>,
}

impl Engine {
    /// A balanced text in braces; before the left brace, tokens are expanded.
    /// Returns the head of the list and its last node. This can happen while
    /// another text is scanned.
    pub(crate) fn scan_general_text(&mut self, xpand: bool) -> R<(Ptr, Ptr)> {
        let (status, index, def_ref) = (self.scanner_status, self.warning_index, self.def_ref);
        let tail = self.scan_toks(false, xpand)?;
        let head = self.def_ref;
        self.scanner_status = status;
        self.warning_index = index;
        self.def_ref = def_ref;
        Ok((head, tail))
    }

    /// The tokens for `\the`, `\unexpanded` or `\detokenize`, as described for
    /// `the_toks` (465).
    pub(crate) fn tokens_of_the(&mut self) -> R<Ptr> {
        if self.cur_chr == 0 {
            return self.the_toks();
        }
        let code = self.cur_chr;
        let org = self.cur_org;
        let (head, tail) = self.scan_general_text(false)?;
        self.cur_org = org;
        if code == DETOKENIZE_CODE {
            let text = self.text_of_tokens(self.link(head));
            self.flush_list(head);
            return Ok(self.character_tokens(&text));
        }
        self.set_link(TEMP_HEAD, self.link(head));
        self.free_avail(head);
        Ok(if tail == head { TEMP_HEAD } else { tail })
    }

    /// `\expanded`
    pub(crate) fn insert_expanded_text(&mut self) -> R {
        let (head, _) = self.scan_general_text(true)?;
        let list = self.link(head);
        self.free_avail(head);
        self.ins_list(list)
    }

    /// The characters that show the token list `p`.
    fn text_of_tokens(&mut self, mut p: Ptr) -> TokenText {
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        let start = self.pool_ptr;
        let mut origins = Vec::new();
        while p != NULL {
            let t = self.info(p);
            if t >= CS_TOKEN_FLAG {
                self.print_cs(t - CS_TOKEN_FLAG);
            } else {
                self.print_character(t & CHAR_MASK);
                if t >> CHAR_BITS == MAC_PARAM {
                    self.print_character(t & CHAR_MASK);
                }
            }
            origins.resize((self.pool_ptr - start) as usize, self.origin(p));
            p = self.link(p);
        }
        self.selector = old_setting;
        let chars = self.str_pool.as_slice()[start as usize..self.pool_ptr as usize].to_vec();
        self.pool_ptr = start;
        TokenText { chars, origins }
    }

    /// Like `str_toks` (464).
    fn character_tokens(&mut self, text: &TokenText) -> Ptr {
        let mut p = TEMP_HEAD;
        self.set_link(p, NULL);
        let mut at = 0;
        while at < text.chars.len() {
            let (c, length) = match text.chars[at] {
                0x80.. if self.unicode => decode(&text.chars[at..]),
                c => (i32::from(c), 1),
            };
            p = self.store_token_after(p, plain_character_token(c), text.origins[at]);
            at += length;
        }
        p
    }

    /// `\scantokens`: reads the characters of a text as if they were in a file.
    pub(crate) fn scan_tokens_as_file(&mut self) -> R {
        let (head, _) = self.scan_general_text(false)?;
        let text = self.text_of_tokens(self.link(head));
        self.flush_list(head);
        let traced = self.tracing_scan_tokens() > 0;
        self.begin_file_reading()?;
        self.cur_input.state = NEW_LINE;
        self.cur_input.name = SCANNED_TEXT_NAME;
        self.cur_input.loc = self.cur_input.start;
        self.cur_input.limit = self.cur_input.start - 1;
        self.line = 0;
        self.input_file[self.cur_input.index as usize] = Some(InFile {
            path: "".into(),
            data: text.chars.into(),
            pos: 0,
            org_base: 0,
            encoding: InputEncoding::Bytes,
            converted: None,
            record: None,
            eof_seen: false,
            scanned: Some(ScannedText {
                origins: Arc::from(text.origins),
                newline: self.new_line_bytes(),
                line_start: 0,
                traced,
            }),
        });
        if traced {
            if self.term_offset > self.config.max_print_line - 3 {
                self.print_ln();
            } else if self.term_offset > 0 || self.file_offset > 0 {
                self.print_char(i32::from(b' '));
            }
            self.open_parens += 1;
            self.print_s("( ");
        }
        Ok(())
    }

    /// The character that ends the lines of a text.
    fn new_line_bytes(&self) -> Vec<u8> {
        match self.new_line_char() {
            c @ 0..=255 if !self.unicode => vec![c as u8],
            c @ 0..=MAX_CHAR if self.unicode => {
                let mut bytes = Vec::new();
                push(c, &mut bytes);
                bytes
            }
            _ => Vec::new(),
        }
    }

    /// The origin of the character at `loc` of a line that is not from a file, or not
    /// with the same bytes.
    #[cold]
    pub(crate) fn origin_in_scanned_text(&self, loc: i32) -> u32 {
        let InState { index, start, .. } = self.cur_input;
        let Some(Some(file)) = self.input_file.get(index as usize) else {
            return 0;
        };
        let (origins, line_start) = match (&file.scanned, &file.converted) {
            (Some(text), _) => (&text.origins, text.line_start),
            (None, Some(line)) => (&line.origins, line.line_start),
            (None, None) => return 0,
        };
        let origin = origins.get(line_start + (loc - start) as usize);
        origin.or(origins.last()).copied().unwrap_or(0)
    }

    /// At the end of a file: inserts `\everyeof`, but only once. False if there is
    /// nothing to insert.
    pub(crate) fn insert_every_eof(&mut self) -> R<bool> {
        let list = self.every_eof();
        let index = self.cur_input.index as usize;
        let Some(Some(file)) = self.input_file.get_mut(index) else {
            return Ok(false);
        };
        if list == NULL || file.eof_seen {
            return Ok(false);
        }
        file.eof_seen = true;
        self.cur_input.limit = self.first - 1;
        self.begin_token_list(list, EVERY_EOF_TEXT)?;
        Ok(true)
    }

    /// `\readline`: the tokens of the line in the buffer, without looking at the
    /// category codes. Returns the new tail of the list that ends at `p`.
    pub(crate) fn store_line_characters(&mut self, mut p: Ptr) -> Ptr {
        let InState {
            loc, limit, index, ..
        } = self.cur_input;
        let line_org = self.line_org[index as usize];
        let mut k = loc;
        while k <= limit {
            let (c, next) = self.buffer_character(k);
            let org = if line_org == 0 {
                0
            } else {
                line_org + (k - loc) as u32
            };
            p = self.store_token_after(p, plain_character_token(c), org);
            k = next;
        }
        p
    }

    /// `\partokenname`: another control sequence for the ends of paragraphs. All
    /// other tokens are ignored.
    pub(crate) fn set_par_token_name(&mut self) -> R {
        self.get_token()?;
        if self.cur_cs != 0 {
            self.par_loc = self.cur_cs;
            self.par_token = self.cur_tok;
        }
        Ok(())
    }

    /// At the end of a box or another list in vertical mode. If `\partokencontext`
    /// is at least `context`, a paragraph that is still open ends with the token
    /// for the end of paragraphs; the current token comes back after it, and the
    /// result is true. Else ends the paragraph here.
    pub(crate) fn end_graf_with_token(&mut self, context: i32) -> R<bool> {
        if self.partoken_context() < context || self.cur_list.mode != HMODE {
            self.end_graf()?;
            return Ok(false);
        }
        self.back_input()?;
        self.cur_tok = self.par_token;
        self.back_input()?;
        self.cur_input.index = INSERTED;
        Ok(true)
    }

    // --- \tracingstacklevels -------------------------------------------------------

    /// Does `\tracingstacklevels` suppress details at `level` of the input stack?
    fn is_too_deep(&self, level: i32) -> bool {
        let limit = self.tracing_stack_levels();
        limit > 0 && level >= limit
    }

    /// Are the arguments of the current macro call left out of the trace? For a
    /// negative limit, pdfTeX omits them everywhere.
    pub(crate) fn omits_arguments(&self) -> bool {
        let limit = self.tracing_stack_levels();
        limit != 0 && self.input_stack.len() as i32 >= limit
    }

    /// Shows the depth `level` of the input stack.
    fn print_stack_level(&mut self, level: i32) {
        self.print_char(i32::from(b'~'));
        if self.is_too_deep(level) {
            self.print_char(i32::from(b'~'));
        } else {
            for _ in 0..level {
                self.print_char(i32::from(b'.'));
            }
        }
    }

    /// 401
    pub(crate) fn trace_macro_call(&mut self, ref_count: Ptr) -> R {
        let level = self.input_stack.len() as i32;
        #[cfg(feature = "luatex")]
        let prefix = self.lua_string_callback(crate::luatex::INPUT_LEVEL_STRING, level)?;
        let too_deep = self.is_too_deep(level);
        self.begin_diagnostic();
        if !too_deep {
            self.print_ln();
        }
        if self.tracing_stack_levels() > 0 {
            self.print_stack_level(level);
        }
        #[cfg(feature = "luatex")]
        if let Some(text) = prefix {
            for c in text.chars() {
                self.print_char(c as i32);
            }
        }
        self.print_cs(self.warning_index);
        if !too_deep {
            self.token_show(ref_count);
        }
        self.end_diagnostic(false);
        Ok(())
    }

    /// `\tracingstacklevels` for the file that has just been opened.
    pub(crate) fn trace_input_file(&mut self) {
        if self.tracing_stack_levels() <= 0 {
            return;
        }
        self.begin_diagnostic();
        self.print_nl("");
        self.print_stack_level(self.input_stack.len() as i32 - 1);
        self.print_s("INPUT ");
        self.print_name_part(self.cur_name);
        self.print_name_part(self.cur_ext);
        self.end_diagnostic(false);
    }

    /// The string `s`, in quotes if there is a space in it.
    fn print_name_part(&mut self, s: i32) {
        self.print_file_name(s, EMPTY_STRING, EMPTY_STRING);
    }
}

/// The token for a character that has lost its category.
fn plain_character_token(c: i32) -> i32 {
    if c == i32::from(b' ') {
        SPACE_TOKEN
    } else {
        OTHER_TOKEN + c
    }
}
