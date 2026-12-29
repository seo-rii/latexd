//! Reading lines from files and from the terminal (parts 3 and 5), file names,
//! the transcript file and `\input` (part 29).
//!
//! Files come from the host as complete byte arrays. Nothing here touches a real
//! file system: the terminal and the transcript are byte vectors too.

use std::sync::Arc;

use crate::constants::*;
use crate::encoding::*;
use crate::host::*;
use crate::state::*;
use crate::strings::EMPTY_STRING;
use crate::xetexcodes::DEFAULT_ENCODING_CODE;

/// 2: the first words on the terminal and in the transcript.
pub const BANNER: &str = "This is TeX, Version 3.141592653";

/// 514: tried when a file without an area is not found (only without the
/// extensions; otherwise the host alone decides where files are).
const TEX_AREA: &str = "TeXinputs:";

// 520, 521
const TEX_FORMAT_AREA: &str = "TeXformats:";
const TEX_FORMAT_DEFAULT: &str = "TeXformats:plain";
const FORMAT_EXTENSION: &str = ".fmt";

/// Where `input_ln` reads from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineSource {
    /// `input_file[n]`
    Input(i32),
    /// `read_file[n]`
    Read(i32),
}

impl Engine {
    // --- lines (31 to 37, 71) ----------------------------------------------

    // 27
    /// Opens `name_of_file` for reading. Files written by this job hide those of
    /// the host. Every request to the host is recorded in `reads`.
    pub fn open_in(&mut self, kind: FileKind) -> Option<InFile> {
        let name = self.name_of_file.clone();
        let own = self.has_own_file(&name);
        let HostFile { path, data } = self.host_file(&name, kind)?;
        let record = if own {
            None
        } else {
            self.reads.len().checked_sub(1)
        };
        if let Some(record) = record
            && matches!(kind, FileKind::Tex)
        {
            // `input_ln` counts from here on.
            self.reads[record].consumed = 0;
        }
        let org_base = if kind == FileKind::Tex {
            self.origins.open(&path, &data)
        } else {
            0
        };
        let (encoding, pos) = if self.unicode {
            self.default_encoding.at_start(&data)
        } else {
            (InputEncoding::Bytes, 0)
        };
        Some(InFile {
            path,
            data,
            pos,
            org_base,
            encoding,
            converted: None,
            record,
            eof_seen: false,
            scanned: None,
        })
    }

    /// Reads a whole file, like `open_in`.
    pub(crate) fn host_file(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        if let Some(data) = self.own_file(name) {
            let path = name.into();
            return Some(HostFile { path, data });
        }
        let file = self.host.0.as_mut().and_then(|host| host.read(name, kind));
        self.reads.push(ReadRecord {
            name: name.to_owned(),
            kind,
            data: file.as_ref().map(|file| file.data.clone()),
            consumed: usize::MAX,
        });
        file
    }

    /// TeX Live finds project files through the path entry `.`.
    pub(crate) fn shown_path(path: &str) -> String {
        let in_project = !path.starts_with(['/', '.']);
        format!("{}{path}", if in_project { "./" } else { "" })
    }

    /// The contents of a file of this job. For a file that is still open, these
    /// are the bytes written so far.
    pub(crate) fn own_file(&mut self, name: &str) -> Option<Arc<[u8]>> {
        let name = plain_name(name);
        let data = match self.open_own_file(name) {
            Some(file) => Arc::from(file.data.as_slice()),
            None => self.closed_own_file(name)?.clone(),
        };
        self.own_file_uses.push(OwnFileUse {
            name: name.to_owned(),
            emptied: false,
        });
        Some(data)
    }

    /// True if this job has written the file or is writing it.
    pub(crate) fn has_own_file(&self, name: &str) -> bool {
        let name = plain_name(name);
        self.open_own_file(name).is_some() || self.closed_own_file(name).is_some()
    }

    fn open_own_file(&self, name: &str) -> Option<&OutFile> {
        let mut open = self.write_file.iter().flatten();
        open.find(|file| plain_name(&file.name) == name)
    }

    fn closed_own_file(&self, name: &str) -> Option<&Arc<[u8]>> {
        let outputs = &self.outputs;
        outputs
            .get(name)
            .or_else(|| outputs.get(&format!("./{name}")))
    }

    // 31
    /// Reads the next line into `buffer[first..last]`, without trailing spaces.
    /// False at the end of the file.
    pub fn input_ln(&mut self, source: LineSource) -> bool {
        self.last = self.first;
        // `read_toks` opens an input level for the line it reads, so that lines
        // of `read_file` have a place for their origin as well.
        let (file, level) = match source {
            LineSource::Input(n) => (self.input_file.get_mut(n as usize), n),
            LineSource::Read(n) => (self.read_file.get_mut(n as usize), self.in_open),
        };
        let Some(Some(file)) = file else {
            return false;
        };
        let start = file.pos.min(file.data.len());
        if let Some(origin) = self.line_org.get_mut(level as usize) {
            *origin = if file.org_base == 0 {
                0
            } else {
                file.org_base + start as u32
            };
        }
        let data = file.data.clone();
        let rest = &data[start..];
        let record = file.record.and_then(|record| self.reads.get_mut(record));
        if rest.is_empty() {
            if let Some(record) = record {
                record.consumed = usize::MAX;
            }
            return false;
        }
        let (length, line_end) = match &mut file.scanned {
            None => file.encoding.line_length(rest),
            Some(text) => {
                text.line_start = start;
                let end = text.newline.as_slice();
                let length = match *end {
                    [] => None,
                    [end] => rest.iter().position(|&c| c == end),
                    _ => rest.windows(end.len()).position(|bytes| bytes == end),
                };
                length.map_or((rest.len(), 0), |length| (length, end.len()))
            }
        };
        file.pos = start + length + line_end;
        if let Some(record) = record {
            // Text after the last line would become a part of it. A line that ends
            // with a carriage return could get a line feed.
            let open_end = line_end == 0 || (rest[length..] == *b"\r");
            let seen = if open_end { usize::MAX } else { file.pos };
            record.consumed = record.consumed.max(seen);
        }
        let line = &rest[..length];
        if self.unicode && file.scanned.is_none() {
            file.converted = None;
            let encoding = file.encoding;
            self.put_unicode_line(line, encoding, level as usize);
        } else {
            self.put_line(line);
        }
        true
    }

    /// `\XeTeXinputencoding`, which changes the open file from its next line on, and
    /// `\XeTeXdefaultencoding`, for files that are opened later.
    pub(crate) fn set_encoding(&mut self, code: i32) -> R {
        self.scan_optional_equals()?;
        self.scan_file_name()?;
        let parts = [self.cur_area, self.cur_name, self.cur_ext];
        let name: Vec<u8> = parts
            .into_iter()
            .flat_map(|s| self.str_bytes(s).to_vec())
            .collect();
        let encoding = InputEncoding::named(&String::from_utf8_lossy(&name));
        if encoding.is_none() {
            self.begin_diagnostic();
            self.print_nl("Unknown encoding `");
            self.print_bytes(&name);
            self.print_s("'; reading as raw bytes");
            self.end_diagnostic(true);
        }
        let encoding = encoding.unwrap_or(InputEncoding::Bytes);
        if code == DEFAULT_ENCODING_CODE {
            self.default_encoding = encoding;
            return Ok(());
        }
        if encoding == InputEncoding::Auto {
            self.print_err("Encoding mode `auto' is not valid for ");
            self.print_esc("XeTeXinputencoding");
            self.help(&[
                "You can't use `auto' encoding here, only for \\XeTeXdefaultencoding.",
                "I'll ignore this and leave the current encoding unchanged.",
            ]);
            return self.error();
        }
        if let Some(Some(file)) = self.input_file.get_mut(self.in_open as usize) {
            file.encoding = encoding;
        }
        Ok(())
    }

    /// Puts a line into the buffer as UTF-8 in the form that the document asks for.
    fn put_unicode_line(&mut self, line: &[u8], encoding: InputEncoding, level: usize) {
        let form = self.input_normalization();
        let converted = encoding.convert(line);
        let text = converted.as_ref().map_or(line, |line| &line.text);
        let normal = normalized(text, form);
        for _ in 0..converted.as_ref().map_or(0, |line| line.invalid) {
            self.begin_diagnostic();
            self.print_nl("Invalid UTF-8 byte or sequence at line ");
            self.print_int(self.line);
            self.print_s(" replaced by U+FFFD.");
            self.end_diagnostic(false);
        }
        self.put_line(normal.as_ref().map_or(text, |line| &line.text));
        let places: Vec<u32> = match (converted, normal) {
            (None, None) => return,
            (Some(line), None) | (None, Some(line)) => line.places,
            (Some(first), Some(second)) => {
                let place = |&at: &u32| first.places[at as usize];
                second.places.iter().map(place).collect()
            }
        };
        let start = std::mem::take(&mut self.line_org[level]);
        if start != 0
            && let Some(Some(file)) = self.input_file.get_mut(level)
        {
            let origins = places.into_iter().map(|place| start + place).collect();
            file.converted = Some(ConvertedOrigins {
                origins,
                line_start: 0,
            });
        }
    }

    /// 31: puts one line into `buffer[first..last]`, without trailing spaces.
    fn put_line(&mut self, line: &[u8]) {
        let first = self.first as usize;
        let end = first + line.len();
        // Room for `end_line_char` and for looking ahead.
        let need = end + 64;
        if self.buffer.len() < need {
            self.buffer.resize(need.max(2 * self.buffer.len()), 0);
        }
        self.buffer[first..end].copy_from_slice(line);
        if !line.is_empty() {
            self.max_buf_stack = self.max_buf_stack.max(end as i32);
        }
        let length = line.iter().rposition(|&c| c != b' ').map_or(0, |k| k + 1);
        self.last = (first + length) as i32;
    }

    /// `input_ln(term_in, true)`
    fn input_ln_from_terminal(&mut self) -> bool {
        self.last = self.first;
        match self.term_in.pop_front() {
            Some(line) => {
                // What the user types is part of the screen.
                self.term_out.extend_from_slice(&line);
                self.term_out.push(b'\n');
                self.put_line(&line);
                true
            }
            None => false,
        }
    }

    // 37
    /// Gets the first line of terminal input. False if there is none.
    pub fn init_terminal(&mut self) -> bool {
        loop {
            self.term_out.extend_from_slice(b"**");
            if !self.input_ln_from_terminal() {
                self.term_out
                    .extend_from_slice(b"\n! End of file on the terminal... why?");
                return false;
            }
            self.cur_input.loc = self.first;
            while self.cur_input.loc < self.last && self.buffer[self.cur_input.loc as usize] == b' '
            {
                self.cur_input.loc += 1;
            }
            if self.cur_input.loc < self.last {
                return true;
            }
            self.term_out
                .extend_from_slice(b"Please type the name of your input file.\n");
        }
    }

    /// True if the engine takes the place of a person at the terminal once more. A
    /// loop that waits for a certain answer must end.
    pub(crate) fn answers_itself(&mut self) -> bool {
        const MAX_ANSWERS: u32 = 1000;
        self.answer_count += 1;
        self.config.unattended && self.answer_count <= MAX_ANSWERS
    }

    // 71
    pub fn term_input(&mut self) -> R {
        if !self.input_ln_from_terminal() {
            if self.config.extended {
                // TeX Live does not show the current line in this message.
                self.cur_input.limit = 0;
            }
            return self.fatal_error("End of file on the terminal!");
        }
        self.term_offset = 0;
        self.selector -= 1;
        self.print_buffer(self.first..self.last);
        self.print_ln();
        self.selector += 1;
        Ok(())
    }

    // --- file names (511 to 533) -------------------------------------------

    /// Makes a string of `s`, which the book has as a constant of the program.
    /// An unfinished string at the end of the pool moves behind the new one.
    pub fn new_string(&mut self, s: &str) -> i32 {
        let start = self.str_start.get(self.str_ptr);
        let unfinished = self.str_pool.as_slice()[start as usize..self.pool_ptr as usize].to_vec();
        self.pool_ptr = start;
        for c in s.bytes() {
            self.append_byte(c);
        }
        let number = self.make_string();
        for c in unfinished {
            self.append_byte(c);
        }
        number
    }

    // 515
    pub fn begin_name(&mut self) {
        self.area_delimiter = 0;
        self.ext_delimiter = 0;
        self.quoted_filename = false;
    }

    // 516
    /// With the extensions, a name can be quoted with `"` to protect spaces; the
    /// quotes do not belong to the name.
    pub fn more_name(&mut self, c: i32) -> bool {
        if c == i32::from(b'"') && self.config.extended {
            self.quoted_filename = !self.quoted_filename;
            return true;
        }
        if c == i32::from(b' ') && !self.quoted_filename {
            return false;
        }
        self.append_char(c);
        // TeX Live: directories end with a slash, and the last period counts.
        let extended = self.config.extended;
        let ends_area = if extended {
            c == i32::from(b'/')
        } else {
            c == i32::from(b'>') || c == i32::from(b':')
        };
        if ends_area {
            self.area_delimiter = self.cur_length();
            self.ext_delimiter = 0;
        } else if c == i32::from(b'.') && (extended || self.ext_delimiter == 0) {
            self.ext_delimiter = self.cur_length();
        }
        true
    }

    // 517
    pub fn end_name(&mut self) {
        if self.area_delimiter == 0 {
            self.cur_area = EMPTY_STRING;
        } else {
            self.cur_area = self.split_string(self.area_delimiter);
        }
        if self.ext_delimiter == 0 {
            self.cur_ext = EMPTY_STRING;
            self.cur_name = self.make_string();
        } else {
            self.cur_name = self.split_string(self.ext_delimiter - self.area_delimiter - 1);
            self.cur_ext = self.make_string();
        }
    }

    /// 517: makes a string of the first `length` characters of the current one.
    fn split_string(&mut self, length: i32) -> i32 {
        let s = self.str_ptr;
        self.str_start.ensure(s + 1);
        self.str_start.set(s + 1, self.str_start.get(s) + length);
        self.str_ptr += 1;
        s
    }

    // 518
    /// With the extensions, a name with spaces is shown in quotes.
    pub fn print_file_name(&mut self, n: i32, a: i32, e: i32) {
        let quoted =
            self.config.extended && [a, n, e].iter().any(|&s| self.str_bytes(s).contains(&b' '));
        if quoted {
            self.print_char(i32::from(b'"'));
        }
        self.slow_print(a);
        self.slow_print(n);
        self.slow_print(e);
        if quoted {
            self.print_char(i32::from(b'"'));
        }
    }

    // 519
    pub fn pack_file_name(&mut self, n: i32, a: i32, e: i32) {
        let bytes = [self.str_bytes(a), self.str_bytes(n), self.str_bytes(e)].concat();
        self.name_of_file = String::from_utf8_lossy(&bytes).into_owned();
    }

    // 529
    /// `pack_cur_name`
    pub fn pack_cur_name(&mut self) {
        self.pack_file_name(self.cur_name, self.cur_area, self.cur_ext);
    }

    // 523
    fn pack_buffered_name(&mut self, area: &str, a: i32, b: i32) {
        let name = String::from_utf8_lossy(&self.buffer[a as usize..b as usize]);
        self.name_of_file = format!("{area}{name}{FORMAT_EXTENSION}");
    }

    // 524
    /// Opens the format file that the first line asks for with `&`, or the plain
    /// format, and moves `loc` behind the name.
    pub fn open_fmt_file(&mut self) -> Option<InFile> {
        let mut j = self.cur_input.loc;
        if self.buffer[j as usize] == b'&' {
            self.cur_input.loc += 1;
            j = self.cur_input.loc;
            self.buffer[self.last as usize] = b' ';
            while self.buffer[j as usize] != b' ' {
                j += 1;
            }
            for area in ["", TEX_FORMAT_AREA] {
                self.pack_buffered_name(area, self.cur_input.loc, j);
                if let Some(file) = self.open_in(FileKind::Format) {
                    self.cur_input.loc = j;
                    return Some(file);
                }
            }
            self.term_out
                .extend_from_slice(b"Sorry, I can't find that format; will try PLAIN.\n");
        }
        self.pack_buffered_name(TEX_FORMAT_DEFAULT, 0, 0);
        let file = self.open_in(FileKind::Format);
        if file.is_some() {
            self.cur_input.loc = j;
        } else {
            self.term_out
                .extend_from_slice(b"I can't find the PLAIN format file!\n");
        }
        file
    }

    // 525
    /// `make_name_string`: `name_of_file` as a string of the pool.
    pub fn make_name_string(&mut self) -> i32 {
        if self.cur_length() > 0 {
            return i32::from(b'?');
        }
        for c in self.name_of_file.clone().bytes() {
            self.append_byte(c);
        }
        self.make_string()
    }

    // 526
    pub fn scan_file_name(&mut self) -> R {
        self.scan_file_name_for(0)
    }

    /// The control sequence `command` is named if the file ends inside of a name in
    /// braces. pdfTeX knows it only for `\input`.
    fn scan_file_name_for(&mut self, command: Ptr) -> R {
        if self.config.extended {
            // Another `\input` is still possible here.
            self.next_non_blank_non_relax()?;
            if self.cur_cmd == LEFT_BRACE {
                self.back_input()?;
                self.cur_cs = command;
                return self.scan_file_name_in_braces();
            }
            self.name_in_progress = true;
            self.begin_name();
        } else {
            self.name_in_progress = true;
            self.begin_name();
            self.next_non_blank()?;
        }
        if self.unicode {
            return self.scan_expanded_name();
        }
        loop {
            if self.cur_cmd > OTHER_CHAR || self.cur_chr > MAX_CHAR {
                self.back_input()?;
                break;
            }
            // A missing closing quote: the name ends with the line.
            if self.quoted_filename
                && self.cur_chr == i32::from(b' ')
                && self.cur_input.state != TOKEN_LIST
                && self.cur_input.loc > self.cur_input.limit
            {
                break;
            }
            if !self.more_name(self.cur_chr) {
                break;
            }
            self.get_x_token()?;
        }
        self.end_name();
        self.name_in_progress = false;
        Ok(())
    }

    /// A fontspec request may expand tokens that construct strings after
    /// the font name and slash have been scanned. Keep the pending name
    /// outside the pool until all expansions have finished. Otherwise a
    /// nested conversion can invalidate the offsets of the area or suffix.
    fn scan_expanded_name(&mut self) -> R {
        let mut name = Vec::new();
        let mut quoted = false;
        loop {
            if self.cur_cmd > OTHER_CHAR || self.cur_chr > MAX_CHAR {
                self.back_input()?;
                break;
            }
            if self.cur_chr == i32::from(b'"') && self.config.extended {
                quoted = !quoted;
            } else if self.cur_chr == i32::from(b' ')
                && (!quoted
                    || (self.cur_input.state != TOKEN_LIST
                        && self.cur_input.loc > self.cur_input.limit))
            {
                break;
            } else {
                name.push(self.cur_chr);
            }
            self.get_x_token()?;
        }
        self.begin_name();
        self.quoted_filename = true;
        for c in name {
            self.more_name(c);
        }
        self.quoted_filename = false;
        self.end_name();
        self.name_in_progress = false;
        Ok(())
    }

    /// A name in braces may contain spaces. Quotes disappear.
    fn scan_file_name_in_braces(&mut self) -> R {
        let (head, _) = self.scan_general_text(true)?;
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        let start = self.pool_ptr;
        self.token_show(head);
        self.selector = old_setting;
        let mut name = Vec::new();
        let mut k = start;
        while k < self.pool_ptr {
            let (c, next) = self.pool_character(k);
            name.push(c);
            k = next;
        }
        self.pool_ptr = start;
        self.flush_list(head);
        self.begin_name();
        self.quoted_filename = true;
        for c in name.into_iter().filter(|&c| c != i32::from(b'"')) {
            self.more_name(c);
        }
        self.quoted_filename = false;
        self.end_name();
        Ok(())
    }

    // 529
    pub fn pack_job_name(&mut self, s: &str) {
        self.cur_area = EMPTY_STRING;
        self.cur_ext = self.new_string(s);
        self.cur_name = self.job_name;
        self.pack_cur_name();
    }

    // 530
    pub fn prompt_file_name(&mut self, s: &str, e: &str) -> R {
        self.ask_for_file_name(s, e)?;
        Ok(())
    }

    /// 530. True if the answer has an extension of its own.
    fn ask_for_file_name(&mut self, s: &str, e: &str) -> R<bool> {
        if s == "input file name" {
            self.print_err("I can't find file `");
        } else {
            self.print_err("I can't write on file `");
        }
        self.print_file_name(self.cur_name, self.cur_area, self.cur_ext);
        self.print_s("'.");
        if e == ".tex" {
            self.show_context();
        }
        if self.config.extended {
            self.print_ln();
            self.print_s("(Press Enter to retry, or Control-D to exit");
            if s != "input file name" {
                self.print_s("; default file extension is `");
                self.print_s(e);
                self.print_char(i32::from(b'\''));
            }
            self.print_char(i32::from(b')'));
            self.print_ln();
        }
        self.print_nl("Please type another ");
        self.print_s(s);
        if self.interaction < SCROLL_MODE {
            return self.fatal_error("*** (job aborted, file error in nonstop mode)");
        }
        self.print_s(": ");
        self.term_input()?;
        // 531
        self.begin_name();
        let mut k = self.first;
        while k < self.last && self.buffer[k as usize] == b' ' {
            k += 1;
        }
        while k < self.last && self.more_name(i32::from(self.buffer[k as usize])) {
            k += 1;
        }
        self.end_name();
        let has_extension = self.cur_ext != EMPTY_STRING;
        if !has_extension {
            self.cur_ext = self.new_string(e);
        }
        self.pack_cur_name();
        Ok(has_extension)
    }

    /// Sets `job_name` for the first time: to the name chosen from outside, else
    /// to `default`.
    fn set_job_name(&mut self, default: impl FnOnce(&mut Self) -> i32) {
        let config = self.config.clone();
        self.job_name = match &config.job_name {
            Some(name) => self.new_string(name),
            None => default(self),
        };
    }

    /// The job name as text.
    pub fn job_name_text(&self) -> String {
        if self.job_name != 0 {
            self.str_text(self.job_name)
        } else {
            let chosen = self.config.job_name.clone();
            chosen.unwrap_or_else(|| "texput".to_owned())
        }
    }

    // 534
    pub fn open_log_file(&mut self) -> R {
        let old_setting = self.selector;
        if self.job_name == 0 {
            self.set_job_name(|engine| engine.new_string("texput"));
        }
        self.pack_job_name(".log");
        self.log_name = self.make_name_string();
        self.selector = LOG_ONLY;
        self.log_opened = true;
        self.print_banner();
        self.print_nl("**");
        let mut l = self.input_stack.first().unwrap_or(&self.cur_input).limit;
        if l >= 0 && i32::from(self.buffer[l as usize]) == self.end_line_char() {
            l -= 1;
        }
        for k in 1..=l {
            self.print(i32::from(self.buffer[k as usize]));
        }
        self.print_ln();
        self.selector = old_setting + 2;
        Ok(())
    }

    // 536
    fn print_banner(&mut self) {
        const MONTHS: &[u8; 36] = b"JANFEBMARAPRMAYJUNJULAUGSEPOCTNOVDEC";
        self.log_file.extend_from_slice(BANNER.as_bytes());
        self.slow_print(self.format_ident);
        self.print_s("  ");
        self.print_int(self.sys_day);
        self.print_char(i32::from(b' '));
        let k = 3 * self.sys_month.clamp(1, 12) as usize;
        self.log_file.extend_from_slice(&MONTHS[k - 3..k]);
        self.print_char(i32::from(b' '));
        self.print_int(self.sys_year);
        self.print_char(i32::from(b' '));
        self.print_two(self.sys_time / 60);
        self.print_char(i32::from(b':'));
        self.print_two(self.sys_time % 60);
    }

    // 537
    pub fn start_input(&mut self) -> R {
        self.scan_file_name_for(self.cur_cs)?;
        let mut has_extension = self.cur_ext != EMPTY_STRING;
        let file = loop {
            self.begin_file_reading()?;
            if let Some(file) = self.open_input_file(has_extension) {
                break file;
            }
            self.end_file_reading();
            if self.job_name != 0 && self.answers_itself() {
                self.print_err("I can't find file `");
                self.print_file_name(self.cur_name, self.cur_area, self.cur_ext);
                self.print_char(i32::from(b'\''));
                self.help(&["The document goes on without this file."]);
                return self.error();
            }
            if self.cur_ext == EMPTY_STRING && !self.config.extended {
                self.cur_ext = self.new_string(".tex");
            }
            has_extension = self.ask_for_file_name("input file name", ".tex")?;
        };
        if self.config.extended {
            self.name_of_file = Self::shown_path(&file.path);
        }
        let index = self.cur_input.index;
        self.input_file[index as usize] = Some(file);
        self.cur_input.name = self.make_name_string();
        if self.config.extended {
            self.split_found_name();
        }
        if self.job_name == 0 {
            self.set_job_name(Self::name_for_job);
            self.open_log_file()?;
        }
        if self.term_offset + self.str_length(self.cur_input.name) > self.config.max_print_line - 2
        {
            self.print_ln();
        } else if self.term_offset > 0 || self.file_offset > 0 {
            self.print_char(i32::from(b' '));
        }
        self.print_char(i32::from(b'('));
        self.open_parens += 1;
        self.slow_print(self.cur_input.name);
        self.cur_input.state = NEW_LINE;
        self.trace_input_file();
        if self.cur_input.name == self.str_ptr - 1 {
            self.flush_string();
            self.cur_input.name = self.cur_name;
        }
        // 538. An empty file counts as one empty line.
        self.line = 1;
        self.input_ln(LineSource::Input(index));
        self.firm_up_the_line()?;
        self.put_end_line_char();
        self.first = self.cur_input.limit + 1;
        self.cur_input.loc = self.cur_input.start;
        Ok(())
    }

    /// 537: the job gets the name of its first file. TeX Live drops the directory and
    /// the extension of the file that was found.
    fn name_for_job(&mut self) -> i32 {
        if !self.config.extended {
            return self.cur_name;
        }
        let path = self.name_of_file.clone();
        let file = path.rsplit('/').next().unwrap_or(&path);
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        self.new_string(if stem.is_empty() { file } else { stem })
    }

    /// Sets `cur_area`, `cur_name` and `cur_ext` to the parts of `name_of_file`.
    fn split_found_name(&mut self) {
        self.begin_name();
        self.quoted_filename = true;
        for c in self.name_of_file.clone().bytes() {
            self.more_name(i32::from(c));
        }
        self.quoted_filename = false;
        self.end_name();
    }

    /// 537: tries the names that `cur_area`, `cur_name` and `cur_ext` can stand
    /// for. `name_of_file` is the last one tried.
    pub(crate) fn open_input_file(&mut self, has_extension: bool) -> Option<InFile> {
        let extended = self.config.extended;
        let ext = if has_extension {
            self.cur_ext
        } else {
            EMPTY_STRING
        };
        self.pack_file_name(self.cur_name, self.cur_area, ext);
        let plain = self.name_of_file.clone();
        let with_tex = format!("{plain}.tex");
        let in_tex_area = |name: &str| format!("{TEX_AREA}{name}");
        let try_tex_area = !extended && self.cur_area == EMPTY_STRING;
        let mut names = Vec::with_capacity(3);
        if !has_extension {
            names.push(with_tex.clone());
            if try_tex_area {
                names.push(in_tex_area(&with_tex));
            }
            names.push(plain);
        } else if !extended {
            names.push(plain.clone());
            if try_tex_area {
                names.push(in_tex_area(&plain));
            }
        } else if plain.ends_with(".tex") {
            // The name has the standard extension already.
            names.extend([plain, with_tex]);
        } else {
            names.extend([with_tex, plain]);
        }
        names.into_iter().find_map(|name| {
            self.name_of_file = name;
            self.open_in(FileKind::Tex)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Knows `a.tex` in the directory `dir`.
    struct OneFile;

    impl Host for OneFile {
        fn read(&mut self, name: &str, _kind: FileKind) -> Option<HostFile> {
            (name == "a.tex").then(|| HostFile {
                path: "dir/a.tex".into(),
                data: b"first  \r\n\n  third line \rlast".as_slice().into(),
            })
        }
    }

    fn engine() -> Box<Engine> {
        let mut engine = Engine::blank(Config::default(), Some(Box::new(OneFile)));
        engine.first = 1;
        engine
    }

    fn lines(engine: &mut Engine, source: LineSource) -> Vec<String> {
        let mut lines = Vec::new();
        while engine.input_ln(source) {
            let line = &engine.buffer[engine.first as usize..engine.last as usize];
            lines.push(String::from_utf8_lossy(line).into_owned());
        }
        lines
    }

    #[test]
    fn lines_end_in_three_ways_and_lose_trailing_spaces() {
        let mut engine = engine();
        engine.name_of_file = "a.tex".into();
        let file = engine.open_in(FileKind::Tex);
        engine.read_file[3] = file;
        assert_eq!(
            lines(&mut engine, LineSource::Read(3)),
            ["first", "", "  third line", "last"]
        );
        assert_eq!(engine.last, engine.first);
        assert_eq!(engine.max_buf_stack, 14);
        assert_eq!(engine.reads.len(), 1);
    }

    /// Knows any name and gives every file the same text.
    struct Text(&'static str);

    impl Host for Text {
        fn read(&mut self, name: &str, _kind: FileKind) -> Option<HostFile> {
            Some(HostFile {
                path: name.into(),
                data: self.0.as_bytes().into(),
            })
        }
    }

    #[test]
    fn a_job_name_with_spaces_is_one_file_name() {
        let config = Config {
            job_name: Some("my job".into()),
            ..Config::default()
        };
        let text = r"\catcode`{=1 \catcode`}=2 \message{<\jobname>}\openin3=\jobname.x \end";
        let mut engine = Engine::initex(config, Some(Box::new(Text(text))));
        engine.run("a");
        let log = String::from_utf8_lossy(&engine.log_file).into_owned();
        assert!(log.contains("<\"my job\">"), "{log}");
        assert_eq!(engine.name_of_file, "my job.x.tex");
    }

    #[test]
    fn line_origins_point_into_the_file() {
        let mut engine = engine();
        engine.name_of_file = "a.tex".into();
        let file = engine.open_in(FileKind::Tex);
        engine.input_file.push(file);
        engine.line_org.push(0);
        let mut offsets = Vec::new();
        while engine.input_ln(LineSource::Input(1)) {
            let (file, offset) = engine.origins.resolve(engine.line_org[1]).unwrap();
            assert_eq!(&*file.path, "dir/a.tex");
            offsets.push(offset);
        }
        assert_eq!(offsets, [0, 9, 10, 24]);
    }

    #[test]
    fn own_files_hide_the_files_of_the_host() {
        let mut engine = engine();
        engine.name_of_file = "a.tex".into();
        engine
            .outputs
            .insert("a.tex".into(), b"mine\n".as_slice().into());
        let file = engine.open_in(FileKind::Tex);
        engine.read_file[0] = file;
        assert_eq!(lines(&mut engine, LineSource::Read(0)), ["mine"]);
        assert!(engine.reads.is_empty());
        engine.name_of_file = "b.tex".into();
        assert!(engine.open_in(FileKind::Tex).is_none());
        assert_eq!(engine.reads[0].data, None);
    }

    #[test]
    fn long_lines_extend_the_buffer() {
        let mut engine = engine();
        engine.term_in.push_back(vec![b' '; 10]);
        engine.term_in.push_back(vec![b'x'; 10_000]);
        assert!(engine.init_terminal());
        assert_eq!((engine.cur_input.loc, engine.last), (1, 10_001));
        assert!(engine.buffer.len() > 10_001);
        let mut screen = b"**          \nPlease type the name of your input file.\n**".to_vec();
        screen.extend_from_slice(&[b'x'; 10_000]);
        screen.push(b'\n');
        assert!(engine.term_out == screen);
        assert!(!engine.init_terminal());
    }
}
