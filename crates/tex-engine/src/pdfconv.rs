//! Expandable commands, read-only quantities and initial parameters of pdfTeX.

use crate::constants::*;
use crate::encoding::utf16;
use crate::extcodes::*;
use crate::host::{FileKind, HostFile};
use crate::md5::{hex, md5};
use crate::pdf::page::{Bytes, LiteralMode};
use crate::pdfship::pdf_date;
use crate::pdfstate::{ColorStack, FileSetup, Object};
use crate::posix_regex::Regex;
use crate::random::Random;
use crate::state::*;

/// `\pdftexversion`
const PDFTEX_VERSION: i32 = 140;
/// `\pdftexrevision`
const PDFTEX_REVISION: &str = "25";
/// `\pdftexbanner`: packages look for the distribution in it.
const PDFTEX_BANNER: &str = "This is pdfTeX, Version 3.141592653-2.6-1.40.25 \
     (TeX Live 2023/Debian) kpathsea version 6.3.5";
/// Largest number of color stacks.
const MAX_COLOR_STACKS: usize = 32768;
/// Subpatterns that `\pdfmatch` keeps without `subcount`.
const DEFAULT_SUBCOUNT: usize = 10;
/// Scaled points in a point of PostScript.
const SP_PER_BP: f64 = 65781.76;

/// What INITEX puts into the integer parameters of pdfTeX; the others are 0.
const INITIAL_INTEGERS: [(i32, i32); 9] = [
    (PDF_COMPRESS_LEVEL_CODE, 9),
    (PDF_DECIMAL_DIGITS_CODE, 3),
    (PDF_IMAGE_RESOLUTION_CODE, 72),
    (PDF_MAJOR_VERSION_CODE, 1),
    (PDF_MINOR_VERSION_CODE, DEFAULT_MINOR_VERSION),
    (PDF_GAMMA_CODE, 1000),
    (PDF_IMAGE_GAMMA_CODE, 2200),
    (PDF_IMAGE_HICOLOR_CODE, 1),
    (SHOW_STREAM_CODE, -1),
];
const DEFAULT_MINOR_VERSION: i32 = 4;

/// The same for dimensions: 72.27pt, -1000pt for "not set", and 1bp.
const INITIAL_DIMENSIONS: [(i32, Scaled); 8] = [
    (PDF_H_ORIGIN_CODE, 4_736_287),
    (PDF_V_ORIGIN_CODE, 4_736_287),
    (PDF_FIRST_LINE_HEIGHT_CODE, -1000 * UNITY),
    (PDF_LAST_LINE_DEPTH_CODE, -1000 * UNITY),
    (PDF_EACH_LINE_HEIGHT_CODE, -1000 * UNITY),
    (PDF_EACH_LINE_DEPTH_CODE, -1000 * UNITY),
    (PDF_IGNORED_DIMEN_CODE, -1000 * UNITY),
    (PDF_PX_DIMEN_CODE, 65_782),
];

impl Engine {
    // --- parameters ---------------------------------------------------------------

    /// The part of section 240 for the parameters of pdfTeX.
    pub(crate) fn set_initial_pdf_parameters(&mut self) {
        for (code, value) in INITIAL_INTEGERS {
            self.set_int_par(code, value);
        }
        for (code, value) in INITIAL_DIMENSIONS {
            self.set_equiv(DIMEN_BASE + code, value);
        }
        #[cfg(feature = "luatex")]
        if self.config.program == crate::state::Program::LuaTex {
            for code in [
                PDF_COMPRESS_LEVEL_CODE,
                PDF_DECIMAL_DIGITS_CODE,
                PDF_MINOR_VERSION_CODE,
                PDF_IMAGE_RESOLUTION_CODE,
            ] {
                self.set_int_par(code, 0);
            }
            self.set_equiv(DIMEN_BASE + PDF_H_ORIGIN_CODE, 0);
            self.set_equiv(DIMEN_BASE + PDF_V_ORIGIN_CODE, 0);
        }
    }

    /// Checks that `\pdfdraftmode` is still what it was at the start of the PDF file.
    pub(crate) fn check_draft_mode(&mut self) -> R {
        let now = self.file_setup();
        let fixed = self.pdf.file_setup.unwrap_or(now);
        if now.draft_mode != fixed.draft_mode {
            self.pdf_error(
                "setup",
                "\\pdfdraftmode can only be changed before anything is written to the output",
            )?;
            self.geq_word_define(INT_BASE + PDF_DRAFTMODE_CODE, fixed.draft_mode);
        }
        Ok(())
    }

    /// Checks that the version of the PDF file is still the one of its first bytes.
    pub(crate) fn check_pdf_version(&mut self) -> R {
        let now = self.file_setup();
        let fixed = self.pdf.file_setup.unwrap_or(now);
        if (now.major_version, now.minor_version) != (fixed.major_version, fixed.minor_version) {
            self.pdf_error(
                "setup",
                "PDF version cannot be changed after data is written to the PDF file",
            )?;
            self.geq_word_define(INT_BASE + PDF_MAJOR_VERSION_CODE, fixed.major_version);
            self.geq_word_define(INT_BASE + PDF_MINOR_VERSION_CODE, fixed.minor_version);
        }
        Ok(())
    }

    fn file_setup(&self) -> FileSetup {
        FileSetup {
            major_version: self.int_par(PDF_MAJOR_VERSION_CODE),
            minor_version: self.int_par(PDF_MINOR_VERSION_CODE),
            draft_mode: self.int_par(PDF_DRAFTMODE_CODE),
        }
    }

    /// Checks and fixes the parameters that a PDF file cannot change after its first
    /// bytes.
    pub(crate) fn begin_pdf_file(&mut self) -> R {
        if self.pdf_output() <= 0 || self.pdf.file_setup.is_some() {
            return Ok(());
        }
        let FileSetup {
            major_version,
            minor_version,
            ..
        } = self.file_setup();
        if major_version < 1 {
            self.print_err("pdfTeX error (invalid pdfmajorversion)");
            self.print_ln();
            self.help(&[
                "The pdfmajorversion must be 1 or greater.",
                "I changed this to 1.",
            ]);
            self.int_error(major_version)?;
            self.geq_word_define(INT_BASE + PDF_MAJOR_VERSION_CODE, 1);
        }
        if !(0..=9).contains(&minor_version) {
            self.print_err("pdfTeX error (invalid pdfminorversion)");
            self.print_ln();
            self.help(&[
                "The pdfminorversion must be between 0 and 9.",
                "I changed this to 4.",
            ]);
            self.int_error(minor_version)?;
            self.geq_word_define(INT_BASE + PDF_MINOR_VERSION_CODE, DEFAULT_MINOR_VERSION);
        }
        let setup = self.file_setup();
        if setup.major_version == 1
            && setup.minor_version < 5
            && self.int_par(PDF_OBJCOMPRESSLEVEL_CODE) > 0
        {
            self.print_pdf_warning(
                "(Object streams): \\pdfobjcompresslevel > 0 requires PDF-1.5 or greater. \
                 Object streams disabled now.",
            );
        }
        self.pdf.file_setup = Some(setup);
        Ok(())
    }

    // --- commands without output ----------------------------------------------------

    /// The seed of a job that does not set one. It depends on nothing but the time
    /// of the job, so that a job can be repeated.
    pub(crate) fn initial_random_seed(&mut self) {
        let seed = self.config.epoch_seconds.rem_euclid(1_000_000) as i32 * 1000;
        self.pdf.random = Random::new(seed);
    }

    /// `\pdfsetrandomseed`
    pub(crate) fn set_random_seed(&mut self) -> R {
        self.scan_int()?;
        self.pdf.random = Random::new(self.cur_val.saturating_abs());
        Ok(())
    }

    /// `\pdfspacefont`: the font with the character for `\pdffakespace`.
    pub(crate) fn set_space_font(&mut self) -> R {
        self.need_pdf_mode("pdfspacefont")?;
        self.pdf.space_font = self.scan_pdf_text()?;
        Ok(())
    }

    // --- quantities -----------------------------------------------------------------

    /// The integer `code` of `last_item`.
    pub(crate) fn pdf_quantity(&mut self, code: i32) -> i32 {
        match code {
            PDFTEX_VERSION_CODE => PDFTEX_VERSION,
            PDF_LAST_OBJ_CODE => self.pdf.last_obj,
            PDF_LAST_XFORM_CODE => self.pdf.last_xform,
            PDF_LAST_XIMAGE_CODE => self.pdf.last_ximage,
            PDF_LAST_XIMAGE_PAGES_CODE => self.pdf.last_ximage_pages,
            PDF_LAST_XIMAGE_COLORDEPTH_CODE => self.pdf.last_ximage_colordepth,
            PDF_LAST_ANNOT_CODE => self.pdf.last_annot,
            PDF_LAST_LINK_CODE => self.pdf.last_link_object(),
            PDF_LAST_X_POS_CODE => self.pdf.last_x_pos,
            PDF_LAST_Y_POS_CODE => self.pdf.last_y_pos,
            PDF_RETVAL_CODE => self.pdf.retval,
            PDF_SHELL_ESCAPE_CODE => self.config.shell_escape,
            RANDOM_SEED_CODE => self.pdf.random.seed,
            ELAPSED_TIME_CODE => {
                let now = self.host.0.as_mut().and_then(|host| host.elapsed_ticks());
                self.pdf.timer.read(now, self.config.timer_step)
            }
            _ => 0,
        }
    }

    // --- expandable commands ----------------------------------------------------------

    /// The part of `conv_toks` for the commands of pdfTeX.
    pub(crate) fn convert_pdf(&mut self) -> R {
        let origin = self.cur_org;
        let text = self.converted_text(self.cur_chr)?;
        let mut tail = TEMP_HEAD;
        self.set_link(tail, NULL);
        for byte in text {
            let token = if byte == b' ' {
                SPACE_TOKEN
            } else {
                OTHER_TOKEN + i32::from(byte)
            };
            tail = self.store_token_after(tail, token, origin);
        }
        self.set_link(GARBAGE, tail);
        self.ins_list(self.link(TEMP_HEAD))
    }

    /// Reads the operands of the command `code` and returns what it expands to.
    fn converted_text(&mut self, code: i32) -> R<Vec<u8>> {
        let name = self.cur_cs;
        Ok(match code {
            PDFTEX_REVISION_CODE => PDFTEX_REVISION.into(),
            PDFTEX_BANNER_CODE => PDFTEX_BANNER.into(),
            PDF_FONT_NAME_CODE | PDF_FONT_OBJNUM_CODE => {
                let (font, object) = self.scan_font_resource()?;
                decimal(if code == PDF_FONT_NAME_CODE {
                    font
                } else {
                    object
                })
            }
            PDF_FONT_SIZE_CODE => {
                let font = self.scan_real_font()?;
                self.points(self.fnt(font).size)
            }
            PDF_PAGE_REF_CODE => self.scan_page_ref()?,
            PDF_XFORM_NAME_CODE => {
                self.scan_int()?;
                let form = match self.pdf.object(self.cur_val) {
                    Some(Object::Form(form)) => form.name,
                    _ => self.missing_object()?,
                };
                decimal(form)
            }
            PDF_XIMAGE_BBOX_CODE => self.scan_image_box()?,
            PDF_ESCAPE_STRING_CODE => escape_string(&self.scan_text_operand(name)?),
            PDF_ESCAPE_NAME_CODE => escape_name(&self.scan_text_operand(name)?),
            PDF_ESCAPE_HEX_CODE => hex(&self.scan_text_operand(name)?).into(),
            PDF_UNESCAPE_HEX_CODE => unescape_hex(&self.scan_text_operand(name)?),
            LEFT_MARGIN_KERN_CODE | RIGHT_MARGIN_KERN_CODE => self.scan_margin_kern(code)?,
            PDF_STRCMP_CODE => {
                let first = self.scan_text_operand(name)?;
                let second = self.scan_text_operand(name)?;
                // XeTeX compares the texts in UTF-16.
                let order = if self.unicode {
                    utf16(&first).cmp(utf16(&second))
                } else {
                    first.cmp(&second)
                };
                decimal(order as i32)
            }
            PDF_COLORSTACK_INIT_CODE => self.scan_new_color_stack(name)?,
            PDF_CREATION_DATE_CODE => pdf_date(self.config.epoch_seconds).into(),
            PDF_FILE_MOD_DATE_CODE => {
                let name = self.scan_text_operand(name)?;
                self.modification_date(&name).unwrap_or_default().into()
            }
            PDF_FILE_SIZE_CODE => {
                let name = self.scan_text_operand(name)?;
                let file = self.named_file(&name);
                file.map_or_else(Vec::new, |(_, file)| file.data.len().to_string().into())
            }
            PDF_MDFIVE_SUM_CODE => self.scan_md5(name)?,
            PDF_FILE_DUMP_CODE => self.scan_file_dump(name)?,
            PDF_MATCH_CODE => self.scan_match(name)?,
            PDF_LAST_MATCH_CODE => self.scan_last_match()?,
            UNIFORM_DEVIATE_CODE => {
                self.scan_int()?;
                decimal(self.pdf.random.uniform(self.cur_val))
            }
            NORMAL_DEVIATE_CODE => decimal(self.pdf.random.normal()),
            PDF_INSERT_HT_CODE => {
                self.scan_register_num()?;
                match self.inserted_height(self.cur_val) {
                    Some(height) => self.points(height),
                    None => b"0pt".into(),
                }
            }
            _ => return self.confusion("convert"),
        })
    }

    /// Scans an expanded general text in the middle of another scan, which can go
    /// on afterwards. `name` is the command for the message about a runaway text; 0
    /// if a keyword stands in between.
    pub(crate) fn scan_text_operand(&mut self, name: i32) -> R<Bytes> {
        let outer = (self.scanner_status, self.warning_index, self.def_ref);
        self.cur_cs = name;
        let text = self.scan_pdf_text()?;
        (self.scanner_status, self.warning_index, self.def_ref) = outer;
        Ok(text)
    }

    /// A dimension as `\the` writes it.
    fn points(&mut self, s: Scaled) -> Vec<u8> {
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        let start = self.pool_ptr;
        self.print_scaled(s);
        self.print_s("pt");
        self.selector = old_setting;
        let text = (start..self.pool_ptr)
            .map(|k| self.str_pool.get(k))
            .collect();
        self.pool_ptr = start;
        text
    }

    /// Tells about a wrong object number and returns 0 in place of the answer.
    fn missing_object(&mut self) -> R<i32> {
        self.pdf_error("ext1", "cannot find referenced object")?;
        Ok(0)
    }

    // --- fonts --------------------------------------------------------------------------

    /// A font identifier other than `\nullfont`.
    fn scan_real_font(&mut self) -> R<i32> {
        self.scan_font_ident()?;
        let font = self.cur_val;
        if font == NULL_FONT {
            self.pdf_error("font", "invalid font identifier")?;
        }
        Ok(font)
    }

    /// Scans a font and returns the number in the name of its resource and its
    /// object. All sizes of a font share them; the first one that is asked for
    /// gives the number.
    fn scan_font_resource(&mut self) -> R<(i32, i32)> {
        let font = self.scan_real_font()?;
        if font == NULL_FONT {
            return Ok((0, 0));
        }
        self.use_pdf_font(font);
        let file = |f: i32| {
            let font = self.fnt(f);
            (self.str_bytes(font.area), self.str_bytes(font.name))
        };
        let wanted = file(font);
        let known = self.pdf.font_objects.iter();
        let known = known.map(|(&f, &object)| (f, object));
        if let Some(known) = known.clone().find(|&(f, _)| file(f) == wanted) {
            return Ok(known);
        }
        Ok((font, self.pdf.font_object(font)))
    }

    // --- boxes ----------------------------------------------------------------------------

    /// The kern that character protrusion put at an end of the line in a box.
    fn scan_margin_kern(&mut self, code: i32) -> R<Vec<u8>> {
        self.scan_register_num()?;
        let line = self.box_(self.cur_val);
        if line == NULL || self.type_(line) != HLIST_NODE {
            self.pdf_error("marginkern", "a non-empty hbox expected")?;
            return Ok(b"0pt".into());
        }
        let kern = if code == LEFT_MARGIN_KERN_CODE {
            self.first_behind_left_skip(line)
        } else {
            self.last_before_right_skip(line)
        };
        let is_margin_kern = kern != NULL
            && !self.is_char_node(kern)
            && self.type_(kern) == KERN_NODE
            && self.subtype(kern) == MARGIN_KERN_NODE;
        Ok(if is_margin_kern {
            self.points(self.width(kern))
        } else {
            b"0pt".into()
        })
    }

    fn is_margin_skip(&self, p: Ptr, code: i32) -> bool {
        !self.is_char_node(p) && self.type_(p) == GLUE_NODE && self.subtype(p) == code + 1
    }

    fn first_behind_left_skip(&self, line: Ptr) -> Ptr {
        let first = self.list_ptr(line);
        if first != NULL && self.is_margin_skip(first, LEFT_SKIP_CODE) {
            self.link(first)
        } else {
            first
        }
    }

    /// The last thing in a line that takes space. The kern stands before the place
    /// where the line was broken, so remains of the break can follow it.
    fn last_before_right_skip(&self, line: Ptr) -> Ptr {
        let mut last = NULL;
        let mut p = self.list_ptr(line);
        while p != NULL {
            let next = self.link(p);
            let is_end = next == NULL && self.is_margin_skip(p, RIGHT_SKIP_CODE);
            if !is_end && !self.is_remains_of_break(p) {
                last = p;
            }
            p = next;
        }
        last
    }

    /// Nodes without any width that can stand at a break. `\parfillskip` is one of
    /// them if it is zero.
    fn is_remains_of_break(&self, p: Ptr) -> bool {
        if self.is_char_node(p) {
            return false;
        }
        match self.type_(p) {
            PENALTY_NODE => true,
            KERN_NODE | MATH_NODE => self.width(p) == 0,
            DISC_NODE => self.pre_break(p) == NULL,
            GLUE_NODE => {
                let spec = self.glue_ptr(p);
                [self.width(spec), self.stretch(spec), self.shrink(spec)] == [0; 3]
            }
            _ => false,
        }
    }

    /// Height that the insertions of class `n` take on the current page, if there
    /// are any.
    fn inserted_height(&self, n: i32) -> Option<Scaled> {
        let mut r = self.link(PAGE_INS_HEAD);
        while r != PAGE_INS_HEAD && self.subtype(r) < n {
            r = self.link(r);
        }
        (r != PAGE_INS_HEAD && self.subtype(r) == n).then(|| self.height(r))
    }

    // --- PDF objects ------------------------------------------------------------------------

    fn scan_page_ref(&mut self) -> R<Vec<u8>> {
        self.scan_int()?;
        let page = self.cur_val;
        if page <= 0 {
            self.pdf_error("pageref", "invalid page number")?;
            return Ok(decimal(0));
        }
        Ok(decimal(self.pdf.page_object(page)))
    }

    /// `\pdfximagebbox`: a coordinate of the page box of an image.
    fn scan_image_box(&mut self) -> R<Vec<u8>> {
        self.scan_int()?;
        let bbox = match self.pdf.object(self.cur_val) {
            Some(Object::Image(image)) => image.info.bbox,
            _ => {
                self.missing_object()?;
                [0.0; 4]
            }
        };
        self.scan_int()?;
        let index = self.cur_val;
        if !(1..=4).contains(&index) {
            self.pdf_error("pdfximagebbox", "invalid parameter")?;
            return Ok(self.points(0));
        }
        Ok(self.points(image_box(bbox)[index as usize - 1]))
    }

    /// `\pdfcolorstackinit`: `page`, `direct` and the initial value.
    fn scan_new_color_stack(&mut self, name: i32) -> R<Vec<u8>> {
        let per_page = self.scan_keyword("page")?;
        let direct = self.scan_keyword("direct")?;
        let initial = self.scan_text_operand(if per_page || direct { 0 } else { name })?;
        if self.pdf.color_stacks.len() >= MAX_COLOR_STACKS {
            self.print_err("Too many color stacks");
            self.help(&[
                "The number of color stacks is limited to 32768.",
                "I'll use the default color stack 0 here.",
            ]);
            self.error()?;
            return Ok(decimal(0));
        }
        self.pdf.color_stacks.push(ColorStack {
            mode: if direct {
                LiteralMode::Direct
            } else {
                LiteralMode::SetOrigin
            },
            per_page,
            current: initial.clone(),
            initial,
            saved: Vec::new(),
        });
        Ok(decimal(self.pdf.color_stacks.len() as i32 - 1))
    }

    // --- files --------------------------------------------------------------------------------

    /// Reads the file that `\input` would find for `name` and returns the full name
    /// too. Quotes in a name only keep its parts together.
    fn named_file(&mut self, name: &[u8]) -> Option<(String, HostFile)> {
        let bytes: Vec<u8> = name.iter().copied().filter(|&byte| byte != b'"').collect();
        let plain = String::from_utf8_lossy(&bytes).into_owned();
        let with_tex = format!("{plain}.tex");
        let names = if plain.ends_with(".tex") {
            [plain, with_tex]
        } else {
            [with_tex, plain]
        };
        names.into_iter().find_map(|name| {
            let file = self.host_file(&name, FileKind::Tex)?;
            Some((name, file))
        })
    }

    /// `\pdffilemoddate`. Files whose date is unknown, those of this job among them,
    /// are as old as the job.
    fn modification_date(&mut self, name: &[u8]) -> Option<String> {
        let (name, _) = self.named_file(name)?;
        let time = if self.has_own_file(&name) {
            None
        } else {
            self.host.0.as_mut().and_then(|host| host.modified(&name))
        };
        Some(pdf_date(time.unwrap_or(self.config.epoch_seconds)))
    }

    /// `\pdfmdfivesum`: of a text, or of a `file`.
    fn scan_md5(&mut self, name: i32) -> R<Vec<u8>> {
        if !self.scan_keyword("file")? {
            return Ok(hex(&md5(&self.scan_text_operand(name)?)).into());
        }
        let file = self.scan_text_operand(0)?;
        Ok(match self.named_file(&file) {
            Some((_, file)) => hex(&md5(&file.data)).into(),
            None => Vec::new(),
        })
    }

    /// `\pdffiledump`: bytes of a file as hexadecimal digits.
    fn scan_file_dump(&mut self, name: i32) -> R<Vec<u8>> {
        let (mut offset, mut length, mut name) = (0, 0, name);
        if self.scan_keyword("offset")? {
            offset = self.scan_file_position(
                "Bad file offset",
                "A file offset must be between 0 and 2^{31}-1,",
            )?;
            name = 0;
        }
        if self.scan_keyword("length")? {
            length = self.scan_file_position(
                "Bad dump length",
                "A dump length must be between 0 and 2^{31}-1,",
            )?;
            name = 0;
        }
        let file = self.scan_text_operand(name)?;
        if length == 0 {
            return Ok(Vec::new());
        }
        let Some((_, file)) = self.named_file(&file) else {
            return Ok(Vec::new());
        };
        let start = offset.min(file.data.len());
        let end = start.saturating_add(length).min(file.data.len());
        Ok(hex(&file.data[start..end]).into())
    }

    fn scan_file_position(&mut self, message: &str, help: &'static str) -> R<usize> {
        self.scan_int()?;
        if self.cur_val < 0 {
            self.print_err(message);
            self.help(&[help, "I changed this one to zero."]);
            self.int_error(self.cur_val)?;
            self.cur_val = 0;
        }
        Ok(self.cur_val as usize)
    }

    // --- regular expressions --------------------------------------------------------------------

    /// `\pdfmatch`: 1 for a match, 0 for none and -1 for a wrong pattern.
    fn scan_match(&mut self, name: i32) -> R<Vec<u8>> {
        let mut name = name;
        let ignore_case = self.scan_keyword("icase")?;
        let mut kept = DEFAULT_SUBCOUNT;
        let has_count = self.scan_keyword("subcount")?;
        if has_count {
            self.scan_int()?;
            kept = usize::try_from(self.cur_val).unwrap_or(DEFAULT_SUBCOUNT);
        }
        if ignore_case || has_count {
            name = 0;
        }
        let pattern = self.scan_text_operand(name)?;
        let subject = self.scan_text_operand(0)?;
        // The library that pdfTeX uses takes the byte 0 for the end of a text.
        let until_zero = |text: Bytes| -> Bytes {
            let zero = text.iter().position(|&byte| byte == 0);
            zero.map_or_else(|| text.clone(), |end| text[..end].into())
        };
        let (pattern, subject) = (until_zero(pattern), until_zero(subject));
        let regex = match Regex::new(&pattern, ignore_case) {
            Ok(regex) => regex,
            Err(error) => {
                self.program_warning(&format!("\\pdfmatch: {}", error.message()), ": ");
                return Ok(decimal(-1));
            }
        };
        let found = regex.find(&subject);
        let is_match = found.is_some();
        self.pdf.match_ranges = found.unwrap_or_default();
        self.pdf.match_ranges.truncate(kept);
        self.pdf.match_subject = subject;
        Ok(decimal(i32::from(is_match)))
    }

    /// `\pdflastmatch`: position and text of a subpattern.
    fn scan_last_match(&mut self) -> R<Vec<u8>> {
        self.scan_int()?;
        if self.cur_val < 0 {
            self.print_err("Bad match number");
            self.help(&[
                "Since I expected zero or a positive number,",
                "I changed this one to zero.",
            ]);
            self.int_error(self.cur_val)?;
            self.cur_val = 0;
        }
        let range = self.pdf.match_ranges.get(self.cur_val as usize);
        Ok(match range {
            Some(&Some((start, end))) => {
                let mut text = format!("{start}->").into_bytes();
                text.extend_from_slice(&self.pdf.match_subject[start..end]);
                text
            }
            _ => b"-1->".into(),
        })
    }
}

fn decimal(n: i32) -> Vec<u8> {
    n.to_string().into()
}

/// A length from a PDF file in scaled points. pdfTeX keeps it as a short floating
/// point number.
pub(crate) fn big_points(value: f64) -> Scaled {
    (f64::from(value as f32) * SP_PER_BP).round() as Scaled
}

/// The page box of an image in scaled points. As in pdfTeX, the upper right corner
/// is the rounded lower left one plus the rounded size.
fn image_box(bbox: [f64; 4]) -> [Scaled; 4] {
    let [left, bottom, right, top] = bbox;
    let (x, y) = (big_points(left), big_points(bottom));
    [
        x,
        y,
        x.saturating_add(big_points(right - left)),
        y.saturating_add(big_points(top - bottom)),
    ]
}

/// The contents of a literal string: without unbalanced parentheses and with
/// printable characters only.
fn escape_string(text: &[u8]) -> Vec<u8> {
    let mut escaped = Vec::with_capacity(text.len());
    for &byte in text {
        match byte {
            b'(' | b')' | b'\\' => escaped.extend([b'\\', byte]),
            b'!'..=b'~' => escaped.push(byte),
            _ => escaped.extend(format!("\\{byte:03o}").bytes()),
        }
    }
    escaped
}

/// A name object without the slash. A name cannot contain the byte 0.
fn escape_name(text: &[u8]) -> Vec<u8> {
    let mut escaped = Vec::with_capacity(text.len());
    for &byte in text {
        match byte {
            0 => {}
            b'#' | b'%' | b'(' | b')' | b'/' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' => {
                escaped.extend(format!("#{byte:02X}").bytes());
            }
            b'!'..=b'~' => escaped.push(byte),
            _ => escaped.extend(format!("#{byte:02X}").bytes()),
        }
    }
    escaped
}

/// Pairs of hexadecimal digits. Other characters are skipped, and a digit without
/// a partner gets a 0.
fn unescape_hex(text: &[u8]) -> Vec<u8> {
    let digits: Vec<u8> = text
        .iter()
        .filter_map(|&byte| char::from(byte).to_digit(16))
        .map(|digit| digit as u8)
        .collect();
    let value = |pair: &[u8]| pair[0] * 16 + pair.get(1).copied().unwrap_or(0);
    digits.chunks(2).map(value).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_timer_can_be_replayed_reset_and_frozen() {
        let config = Config {
            timer_step: 19,
            ..Config::default()
        };
        let mut engine = Engine::initex(config, None);
        let status = engine.run(concat!(
            r"\count11=\pdfelapsedtime \count12=\pdfelapsedtime ",
            r"\pdfresettimer \count13=\pdfelapsedtime \count14=\pdfelapsedtime \end"
        ));
        assert_eq!(status, SPOTLESS);
        assert_eq!([11, 12, 13, 14].map(|n| engine.count(n)), [0, 19, 0, 19]);
        let snapshot = engine.snapshot();
        assert_eq!(engine.pdf_quantity(ELAPSED_TIME_CODE), 38);
        engine.restore(&snapshot);
        assert_eq!(engine.pdf_quantity(ELAPSED_TIME_CODE), 38);
        let config = Config {
            timer_step: 0,
            ..Config::default()
        };
        let mut frozen = Engine::initex(config, None);
        assert_eq!(frozen.pdf_quantity(ELAPSED_TIME_CODE), 0);
        assert_eq!(frozen.pdf_quantity(ELAPSED_TIME_CODE), 0);
    }

    #[test]
    fn pdf_timer_uses_host_ticks_and_bounds_the_result() {
        let mut timer = crate::pdfstate::PdfTimer::default();
        assert_eq!(timer.read(Some(1000), 0), 1000);
        timer.reset(Some(1234));
        assert_eq!(timer.read(Some(1410), 0), 176);
        assert_eq!(timer.read(Some(1000), 0), 0);
        assert_eq!(timer.read(Some(u64::MAX), 0), i32::MAX);
    }

    #[test]
    fn texts_are_escaped_for_pdf() {
        assert_eq!(
            escape_string(b"a (\\)\0\xE9~\x7F"),
            br"a\040\(\\\)\000\351~\177"
        );
        assert_eq!(escape_name(b"a b\0/#\xE9'~\x7F"), b"a#20b#2F#23#E9'~#7F");
        assert_eq!(unescape_hex(b"4a 4B-4x"), b"JK@");
        assert_eq!(unescape_hex(b""), b"");
    }

    #[test]
    fn image_boxes_are_rounded_like_those_of_pdftex() {
        // Boxes of real files and what \number\dimexpr\pdfximagebbox gave for them.
        assert_eq!(
            image_box([-37.0, -24.493, 476.165473, 456.686]),
            [-2_433_925, -1_611_193, 31_323_003, 30_041_608]
        );
        assert_eq!(
            image_box([41.0, -19.663, 553.567709, 770.8058]),
            [2_697_052, -1_293_467, 36_414_657, 50_704_963]
        );
    }
}
