//! Extensions (part 53): `\openout`, `\write`, `\closeout`, `\special`,
//! `\immediate` and `\setlanguage`.

use std::sync::Arc;

use crate::constants::*;
use crate::extcodes::*;
use crate::host::{OutFile, OwnFileUse, plain_name};
use crate::state::*;
use crate::strings::EMPTY_STRING;
use crate::xetexcodes::*;

/// The stream of `\write18`, which stands for the shell of the system.
const SHELL_STREAM: i32 = 18;

impl Engine {
    /// 1355
    pub fn print_write_whatsit(&mut self, s: &str, p: i32) {
        self.print_esc(s);
        let stream = self.write_stream(p);
        if stream < 16 {
            self.print_int(stream);
        } else if stream == 16 {
            self.print_char(i32::from(b'*'));
        } else {
            self.print_char(i32::from(b'-'));
        }
    }

    /// 1368
    pub fn special_out(&mut self, p: i32) {
        self.synch_h();
        self.synch_v();
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        // The string pool grows, so the length has no limit.
        self.show_token_list(self.link(self.write_tokens(p)), NULL, i32::MAX);
        self.selector = old_setting;
        let length = self.cur_length();
        if length < 256 {
            self.dvi_out(XXX1);
            self.dvi_out(length);
        } else {
            self.dvi_out(XXX4);
            self.dvi_four(length);
        }
        self.dvi_out_cur_string();
    }

    /// Expands the tokens of a `\write`; the result is at `def_ref`.
    pub(crate) fn expand_write_tokens(&mut self, tokens: Ptr) -> R {
        // 1371
        let q = self.get_avail();
        self.set_info(q, RIGHT_BRACE_TOKEN + i32::from(b'}'));
        let r = self.get_avail();
        self.set_link(q, r);
        self.set_info(r, END_WRITE_TOKEN);
        self.ins_list(q)?;
        self.begin_token_list(tokens, WRITE_TEXT)?;
        let q = self.get_avail();
        self.set_info(q, LEFT_BRACE_TOKEN + i32::from(b'{'));
        self.ins_list(q)?;
        let old_mode = self.cur_list.mode;
        self.cur_list.mode = 0;
        self.cur_cs = self.write_loc;
        self.scan_toks(false, true)?;
        self.get_token()?;
        if self.cur_tok != END_WRITE_TOKEN {
            // 1372
            self.print_err("Unbalanced write command");
            self.help(&[
                "On this page there's a \\write with fewer real {'s than }'s.",
                "I can't handle that very well; good luck.",
            ]);
            self.error()?;
            loop {
                self.get_token()?;
                if self.cur_tok == END_WRITE_TOKEN {
                    break;
                }
            }
        }
        self.cur_list.mode = old_mode;
        self.end_token_list()
    }

    /// 1370
    pub fn write_out(&mut self, p: i32) -> R {
        #[cfg(feature = "luatex")]
        if self.write_stream(p) == crate::luatex::LATE_STREAM {
            return self.late_lua(p);
        }
        self.expand_write_tokens(self.write_tokens(p))?;
        let old_setting = self.selector;
        let j = self.write_stream(p);
        if j == SHELL_STREAM {
            self.refuse_shell_command();
            return Ok(());
        }
        if self.write_open[j as usize] {
            self.selector = j;
        } else {
            if j == 17 && self.selector == TERM_AND_LOG {
                self.selector = LOG_ONLY;
            }
            self.print_nl("");
        }
        self.token_show(self.def_ref);
        self.print_ln();
        self.flush_list(self.def_ref);
        self.selector = old_setting;
        Ok(())
    }

    /// `\write18` tells the transcript what it would have done.
    fn refuse_shell_command(&mut self) {
        let old_setting = self.begin_transcript_note();
        self.print_nl("runsystem(");
        self.token_show(self.def_ref);
        self.print_s(")...disabled.");
        self.end_transcript_note(old_setting);
        self.flush_list(self.def_ref);
    }

    /// The remark of TeX Live about the file that `\openout` opened.
    fn show_open_name(&mut self, stream: i32) {
        if !self.config.extended || !self.log_opened {
            return;
        }
        let old_setting = self.begin_transcript_note();
        self.print_nl("\\openout");
        self.print_int(stream);
        self.print_s(" = `");
        self.print_file_name(self.cur_name, self.cur_area, self.cur_ext);
        self.print_s("'.");
        self.end_transcript_note(old_setting);
    }

    /// Selects the transcript, and with `\tracingonline` the terminal too.
    fn begin_transcript_note(&mut self) -> i32 {
        let old_setting = self.selector;
        self.selector = if !self.log_opened {
            TERM_ONLY
        } else if self.tracing_online() <= 0 {
            LOG_ONLY
        } else {
            TERM_AND_LOG
        };
        old_setting
    }

    fn end_transcript_note(&mut self, old_setting: i32) {
        self.print_nl("");
        self.print_ln();
        self.selector = old_setting;
    }

    /// 1373
    pub fn out_what(&mut self, p: i32) -> R {
        match self.subtype(p) {
            OPEN_NODE | WRITE_NODE | CLOSE_NODE => self.write_work(p)?,
            SPECIAL_NODE if self.pdf.shipping => self.special_in_page(p),
            SPECIAL_NODE => self.special_out(p),
            LANGUAGE_NODE => {}
            _ => return self.confusion("ext4"),
        }
        Ok(())
    }

    // 1374: opening an output file cannot fail.
    fn write_work(&mut self, p: Ptr) -> R {
        if self.ship.doing_leaders {
            return Ok(());
        }
        if self.subtype(p) == WRITE_NODE {
            return self.write_out(p);
        }
        let j = self.write_stream(p);
        self.close_write_file(j);
        if self.subtype(p) != CLOSE_NODE && j < 16 {
            self.cur_name = self.open_name(p);
            self.cur_area = self.open_area(p);
            self.cur_ext = self.open_ext(p);
            if self.cur_ext == EMPTY_STRING {
                self.cur_ext = self.new_string(".tex");
            }
            self.pack_cur_name();
            self.show_open_name(j);
            self.outputs.remove(&self.name_of_file);
            self.own_file_uses.push(OwnFileUse {
                name: plain_name(&self.name_of_file).to_owned(),
                emptied: true,
            });
            self.write_file[j as usize] = Some(OutFile {
                name: self.name_of_file.clone(),
                data: Vec::new(),
            });
            self.write_open[j as usize] = true;
        }
        Ok(())
    }

    /// `a_close(write_file[j])` if the stream is open: the data becomes one of the
    /// files written by this job.
    pub(crate) fn close_write_file(&mut self, j: i32) {
        let j = j as usize;
        if self.write_open[j] {
            self.write_open[j] = false;
            if let Some(file) = self.write_file[j].take() {
                self.outputs.insert(file.name, Arc::from(file.data));
            }
        }
    }

    /// 1349: the node gets the origin of the current token.
    pub fn new_whatsit(&mut self, s: i32, w: i32) {
        let p = self.get_node(w);
        self.set_type(p, WHATSIT_NODE);
        self.set_subtype(p, s);
        self.set_origin(p, self.cur_org);
        self.tail_append(p);
    }

    /// 1350
    pub fn new_write_whatsit(&mut self, w: i32) -> R {
        self.new_whatsit(self.cur_chr, w);
        if w != WRITE_NODE_SIZE {
            self.scan_four_bit_int()?;
        } else {
            self.scan_int()?;
            if self.cur_val < 0 {
                self.cur_val = 17;
            } else if self.cur_val > 15 && !(self.config.extended && self.cur_val == SHELL_STREAM) {
                self.cur_val = 16;
            }
        }
        self.set_write_stream(self.cur_list.tail, self.cur_val);
        Ok(())
    }

    /// 1348
    pub fn do_extension(&mut self) -> R {
        match self.cur_chr {
            OPEN_NODE => {
                // 1351
                self.new_write_whatsit(OPEN_NODE_SIZE)?;
                self.scan_optional_equals()?;
                self.scan_file_name()?;
                let tail = self.cur_list.tail;
                self.set_open_name(tail, self.cur_name);
                self.set_open_area(tail, self.cur_area);
                self.set_open_ext(tail, self.cur_ext);
            }
            #[cfg(feature = "luatex")]
            code if code >= crate::luatex::SLOT_BASE => {
                self.call_lua_slot(code - crate::luatex::SLOT_BASE)?
            }
            #[cfg(feature = "luatex")]
            crate::luatex::catcodes::INIT => self.make_cat_table(false)?,
            #[cfg(feature = "luatex")]
            crate::luatex::catcodes::SAVE => self.make_cat_table(true)?,
            #[cfg(feature = "luatex")]
            crate::luatex::CALL_SLOT => {
                self.scan_int()?;
                self.call_lua_slot(self.cur_val)?;
            }
            #[cfg(feature = "luatex")]
            crate::luatex::PDF_EXTENSION => self.lua_pdf_extension(false)?,
            #[cfg(feature = "luatex")]
            crate::luatex::LATE_CODE => {
                self.new_whatsit(WRITE_NODE, WRITE_NODE_SIZE);
                self.set_write_stream(self.cur_list.tail, crate::luatex::LATE_STREAM);
                self.scan_toks(false, false)?;
                self.set_write_tokens(self.cur_list.tail, self.def_ref);
            }
            WRITE_NODE => {
                // 1352
                let k = self.cur_cs;
                self.new_write_whatsit(WRITE_NODE_SIZE)?;
                self.cur_cs = k;
                self.scan_toks(false, false)?;
                self.set_write_tokens(self.cur_list.tail, self.def_ref);
            }
            CLOSE_NODE => {
                // 1353
                self.new_write_whatsit(WRITE_NODE_SIZE)?;
                self.set_write_tokens(self.cur_list.tail, NULL);
            }
            SPECIAL_NODE => {
                // 1354
                self.new_whatsit(SPECIAL_NODE, WRITE_NODE_SIZE);
                self.set_write_stream(self.cur_list.tail, NULL);
                self.scan_toks(false, true)?;
                self.set_write_tokens(self.cur_list.tail, self.def_ref);
            }
            IMMEDIATE_CODE => {
                // 1375
                self.get_x_token()?;
                #[cfg(feature = "luatex")]
                if self.cur_cmd == EXTENSION && self.cur_chr == crate::luatex::PDF_EXTENSION {
                    return self.lua_pdf_extension(true);
                }
                if self.cur_cmd == EXTENSION && Self::can_be_immediate(self.cur_chr) {
                    let code = self.cur_chr;
                    self.do_pdf_extension()?;
                    self.finish_immediate_object(code)?;
                } else if self.cur_cmd == EXTENSION && self.cur_chr <= CLOSE_NODE {
                    let p = self.cur_list.tail;
                    self.do_extension()?;
                    self.out_what(self.cur_list.tail)?;
                    self.flush_node_list(self.cur_list.tail);
                    self.cur_list.tail = p;
                    self.set_link(p, NULL);
                } else {
                    self.back_input()?;
                }
            }
            SET_LANGUAGE_CODE => {
                // 1377
                if self.cur_list.mode.abs() != HMODE {
                    self.report_illegal_case()?;
                } else {
                    self.new_whatsit(LANGUAGE_NODE, SMALL_NODE_SIZE);
                    self.scan_int()?;
                    self.cur_list.clang = if self.cur_val <= 0 || self.cur_val > 255 {
                        0
                    } else {
                        self.cur_val
                    };
                    self.set_language_fields();
                }
            }
            INPUT_ENCODING_CODE | DEFAULT_ENCODING_CODE => self.set_encoding(self.cur_chr)?,
            #[cfg(feature = "opentype")]
            XETEX_GLYPH => self.insert_native_glyph()?,
            #[cfg(feature = "opentype")]
            XETEX_LINEBREAK_LOCALE => {
                self.scan_file_name()?;
                // Global even inside a group. An empty quoted name disables
                // the algorithm. XeTeX reads the locale from the name part.
                self.unicode_line_breaks = [self.cur_area, self.cur_name, self.cur_ext]
                    .iter()
                    .any(|&s| !self.str_bytes(s).is_empty());
                self.line_break_style =
                    crate::nativeword::BreakStyle::for_locale(&self.str_text(self.cur_name));
            }
            #[cfg(feature = "opentype")]
            XETEX_PIC_FILE | XETEX_PDF_FILE => self.scan_picture(self.cur_chr)?,
            RESET_TIMER_CODE => {
                let now = self.host.0.as_mut().and_then(|host| host.elapsed_ticks());
                self.pdf.timer.reset(now);
            }
            SET_RANDOM_SEED_CODE => self.set_random_seed()?,
            PDF_SPACE_FONT_CODE => self.set_space_font()?,
            PDF_FONT_EXPAND_CODE => self.expand_font()?,
            _ => self.do_pdf_extension()?,
        }
        Ok(())
    }

    /// 1376
    pub fn fix_language(&mut self) {
        let l = match self.language() {
            language @ 1..=255 => language,
            _ => 0,
        };
        if l != self.cur_list.clang {
            self.new_whatsit(LANGUAGE_NODE, SMALL_NODE_SIZE);
            self.cur_list.clang = l;
            self.set_language_fields();
        }
    }

    // The common end of 1376 and 1377: fills the language node at the tail.
    fn set_language_fields(&mut self) {
        let tail = self.cur_list.tail;
        self.set_what_lang(tail, self.cur_list.clang);
        let lhm = self.norm_min(self.left_hyphen_min());
        self.set_what_lhm(tail, lhm);
        let rhm = self.norm_min(self.right_hyphen_min());
        self.set_what_rhm(tail, rhm);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_stream_becomes_a_file_of_the_job() {
        let mut e = Engine::blank(Config::default(), None);
        e.close_write_file(3);
        e.close_write_file(17);
        e.write_open[3] = true;
        e.write_file[3] = Some(OutFile {
            name: "a.aux".into(),
            data: b"x\n".to_vec(),
        });
        e.close_write_file(3);
        assert!(!e.write_open[3] && e.write_file[3].is_none());
        assert_eq!(&*e.outputs["a.aux"], b"x\n");
    }
}
