//! Expandable primitives in the optional LuaTeX profile.
pub(crate) mod attributes;
mod boxes;
pub(crate) mod catcodes;
mod compression;
mod data;
mod filter;
mod font;
#[cfg(feature = "opentype")]
mod fontloader;
mod inputs;
mod library;
mod methods;
mod modules;
#[cfg(feature = "opentype")]
mod native;
mod pdfe;
mod runtime;
use inputs::InputToken;
pub(crate) use runtime::Job;
use runtime::{Call, CallbackValue, Effect};

use crate::constants::*;
use crate::extcodes::{EXT_PRIMITIVES, Primitive, SCANNED_TEXT_NAME};
use crate::state::*;
use std::sync::OnceLock;

pub(crate) const START_PAGE_NUMBER: u16 = 1;
pub(crate) const STOP_PAGE_NUMBER: u16 = 2;
pub(crate) const STOP_RUN: u16 = 4;
pub(crate) const FINISH_PDFPAGE: u16 = 8;
pub(crate) const PRE_DUMP: u16 = 16;
pub(crate) const PROCESS_JOBNAME: u16 = 32;
pub(crate) const INPUT_LEVEL_STRING: u16 = 64;
pub(crate) const PRE_LINEBREAK_FILTER: u16 = 128;
pub(crate) const HPACK_FILTER: u16 = 256;
pub(crate) const DEFINE_FONT: u16 = 1024;

// The Lua worker uses compact, disjoint keys for counts, dimensions
// and attributes. Reads and committed writes must resolve identically.
const ATTRIBUTE_KEY: i32 = 2 * MAX_REGISTERS;
const LAST_REGISTER_KEY: i32 = ATTRIBUTE_KEY + attributes::MAX_NUMBER;

fn register_address(key: i32) -> Ptr {
    if key < MAX_REGISTERS {
        COUNT_BASE + key
    } else if key < ATTRIBUTE_KEY {
        SCALED_BASE + (key - MAX_REGISTERS)
    } else {
        attributes::BASE + (key - ATTRIBUTE_KEY)
    }
}

// A deferred chunk owns an unexpanded token list like a write. Ordinary
// writes normalize stream numbers to 0..=18 before storing their nodes.
pub(crate) const LATE_STREAM: i32 = 19;
pub(crate) const LATE_CODE: i32 = 200;
pub(crate) const LUA_DEF: i32 = 201;
pub(crate) const CALL_SLOT: i32 = 202;
pub(crate) const PDF_EXTENSION: i32 = 203;
// Keep dynamic operands out of the range of ordinary conversion and
// extension codes. The command selects expandable or protected dispatch.
pub(crate) const SLOT_BASE: i32 = 65536;
const DIRECT: i32 = 200;
const ESCAPE: i32 = 201;
const REVISION: i32 = 202;
const FUNCTION: i32 = 203;
const PDF_VARIABLE: i32 = 204;
pub(crate) const VERSION_CODE: i32 = 200;
pub(crate) const CONVERSIONS: &[i32] = &[DIRECT, ESCAPE, REVISION, FUNCTION, PDF_VARIABLE];

// Expansion must leave an assignable token behind, including in an edef.
// Reserve names outside the normal command vocabulary for these registers.
const VARIABLES: &[Primitive] = &[
    (
        "pdfvariable horigin",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_H_ORIGIN_CODE,
    ),
    (
        "pdfvariable vorigin",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_V_ORIGIN_CODE,
    ),
    (
        "pdfvariable linkmargin",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_LINK_MARGIN_CODE,
    ),
    (
        "pdfvariable destmargin",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_DEST_MARGIN_CODE,
    ),
    (
        "pdfvariable threadmargin",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_THREAD_MARGIN_CODE,
    ),
    (
        "pdfvariable compresslevel",
        ASSIGN_INT,
        INT_BASE + PDF_COMPRESS_LEVEL_CODE,
    ),
    (
        "pdfvariable objcompresslevel",
        ASSIGN_INT,
        INT_BASE + PDF_OBJCOMPRESSLEVEL_CODE,
    ),
    (
        "pdfvariable majorversion",
        ASSIGN_INT,
        INT_BASE + PDF_MAJOR_VERSION_CODE,
    ),
    (
        "pdfvariable minorversion",
        ASSIGN_INT,
        INT_BASE + PDF_MINOR_VERSION_CODE,
    ),
    (
        "pdfvariable decimaldigits",
        ASSIGN_INT,
        INT_BASE + PDF_DECIMAL_DIGITS_CODE,
    ),
    (
        "pdfvariable imageresolution",
        ASSIGN_INT,
        INT_BASE + PDF_IMAGE_RESOLUTION_CODE,
    ),
    (
        "pdfvariable pkresolution",
        ASSIGN_INT,
        INT_BASE + PDF_PK_RESOLUTION_CODE,
    ),
    (
        "pdfvariable inclusionerrorlevel",
        ASSIGN_INT,
        INT_BASE + PDF_INCLUSION_ERRORLEVEL_CODE,
    ),
    (
        "pdfvariable uniqueresname",
        ASSIGN_INT,
        INT_BASE + PDF_UNIQUE_RESNAME_CODE,
    ),
    (
        "pdfvariable inclusioncopyfonts",
        ASSIGN_INT,
        INT_BASE + PDF_INCLUSION_COPY_FONTS_CODE,
    ),
    (
        "pdfvariable gentounicode",
        ASSIGN_INT,
        INT_BASE + PDF_GEN_TOUNICODE_CODE,
    ),
    ("pdfvariable pageattr", ASSIGN_TOKS, PDF_PAGE_ATTR_LOC),
    ("pdfvariable pagesattr", ASSIGN_TOKS, PDF_PAGES_ATTR_LOC),
    (
        "pdfvariable pageresources",
        ASSIGN_TOKS,
        PDF_PAGE_RESOURCES_LOC,
    ),
    ("pdfvariable pkmode", ASSIGN_TOKS, PDF_PK_MODE_LOC),
];

pub(crate) fn primitives() -> &'static [Primitive] {
    static TABLE: OnceLock<Vec<Primitive>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut p: Vec<_> = EXT_PRIMITIVES
            .iter()
            .copied()
            .filter(|(name, _, _)| !name.starts_with("pdf") && !name.starts_with("ifpdf"))
            .collect();
        p.extend(
            crate::xetexcodes::extended_primitives(Program::XeTex)
                .iter()
                .filter(|(name, _, _)| name.starts_with('U'))
                .copied(),
        );
        p.extend([
            ("attribute", REGISTER, attributes::REGISTER_CODE),
            ("attributedef", SHORTHAND_DEF, attributes::DEF_CODE),
            ("catcodetable", ASSIGN_INT, catcodes::SELECT),
            ("initcatcodetable", EXTENSION, catcodes::INIT),
            ("savecatcodetable", EXTENSION, catcodes::SAVE),
            ("directlua", CONVERT, DIRECT),
            ("lastnamedcs", CS_NAME, 1),
            ("latelua", EXTENSION, LATE_CODE),
            ("luafunction", CONVERT, FUNCTION),
            ("luadef", SHORTHAND_DEF, LUA_DEF),
            ("luafunctioncall", EXTENSION, CALL_SLOT),
            ("pdfvariable", CONVERT, PDF_VARIABLE),
            ("pdfextension", EXTENSION, PDF_EXTENSION),
            ("luaescapestring", CONVERT, ESCAPE),
            ("luatexrevision", CONVERT, REVISION),
            ("luatexversion", LAST_ITEM, VERSION_CODE),
            ("outputmode", ASSIGN_INT, INT_BASE + PDF_OUTPUT_CODE),
            ("pagewidth", ASSIGN_DIMEN, DIMEN_BASE + PDF_PAGE_WIDTH_CODE),
            (
                "pageheight",
                ASSIGN_DIMEN,
                DIMEN_BASE + PDF_PAGE_HEIGHT_CODE,
            ),
        ]);
        p.extend_from_slice(VARIABLES);
        p
    })
}

impl Engine {
    // Longer keywords such as trailerid must win over a shared prefix.
    pub(crate) fn lua_pdf_extension(&mut self, immediate: bool) -> R {
        use crate::extcodes::*;
        for (name, code) in [
            ("literal", PDF_LITERAL_NODE),
            ("colorstack", PDF_COLORSTACK_NODE),
            ("setmatrix", PDF_SETMATRIX_NODE),
            ("save", PDF_SAVE_NODE),
            ("restore", PDF_RESTORE_NODE),
            ("obj", PDF_OBJ_CODE),
            ("refobj", PDF_REFOBJ_NODE),
            ("annot", PDF_ANNOT_NODE),
            ("startlink", PDF_START_LINK_NODE),
            ("endlink", PDF_END_LINK_NODE),
            ("outline", PDF_OUTLINE_CODE),
            ("dest", PDF_DEST_NODE),
            ("thread", PDF_THREAD_NODE),
            ("startthread", PDF_START_THREAD_NODE),
            ("endthread", PDF_END_THREAD_NODE),
            ("info", PDF_INFO_CODE),
            ("catalog", PDF_CATALOG_CODE),
            ("names", PDF_NAMES_CODE),
            ("fontattr", PDF_FONT_ATTR_CODE),
            ("includechars", PDF_INCLUDE_CHARS_CODE),
            ("mapfile", PDF_MAP_FILE_CODE),
            ("mapline", PDF_MAP_LINE_CODE),
            ("trailerid", PDF_TRAILER_ID_CODE),
            ("trailer", PDF_TRAILER_CODE),
            ("glyphtounicode", PDF_GLYPH_TO_UNICODE_CODE),
        ] {
            if self.scan_keyword(name)? {
                self.cur_chr = code;
                self.do_pdf_extension()?;
                if immediate && Self::can_be_immediate(code) {
                    self.finish_immediate_object(code)?;
                }
                return Ok(());
            }
        }
        self.print_err("Unknown PDF extension");
        self.help(&["Check the keyword after pdfextension."]);
        self.error()
    }

    // Construct a parameterless macro from literal character tokens. Never
    // interpret a backslash or parameter marker as an ordinary character if
    // the selected table would give it special meaning.
    fn lua_text_macro(&mut self, name: &str, body: &str, table: i32, global: bool) -> R {
        let mut tokens = Vec::with_capacity(body.len());
        let mut skip_spaces = true;
        for ch in body.chars() {
            let c = ch as i32;
            match self.lua_cat_code(table, c) {
                Some(SPACER) => {
                    if !skip_spaces {
                        tokens.push(SPACE_TOKEN);
                    }
                    skip_spaces = true;
                }
                Some(IGNORE) => {}
                Some(
                    cmd @ (LEFT_BRACE | RIGHT_BRACE | MATH_SHIFT | TAB_MARK | SUP_MARK | SUB_MARK
                    | LETTER | OTHER_CHAR),
                ) => {
                    tokens.push((cmd << CHAR_BITS) + c);
                    skip_spaces = false;
                }
                _ => {
                    self.print_err("Unsupported character in token.set_macro");
                    self.help(&["Only literal text and groups are supported."]);
                    return self.error();
                }
            }
        }
        let cs = self.lua_control_sequence(name.as_bytes());
        if cs == UNDEFINED_CONTROL_SEQUENCE {
            return self.overflow("hash size", HASH_SIZE);
        }
        let head = self.get_avail();
        self.set_token_ref_count(head, NULL);
        let mut tail = self.store_token_after(head, END_MATCH_TOKEN, self.cur_org);
        for t in tokens {
            tail = self.store_token_after(tail, t, self.cur_org);
        }
        if global {
            self.geq_define(cs, CALL, head);
            Ok(())
        } else {
            self.eq_define(cs, CALL, head)
        }
    }

    fn lua_insert_tokens<'a>(&mut self, tokens: impl Iterator<Item = &'a InputToken>) -> R {
        let mut inserted = NULL;
        for token in tokens {
            let value = match token {
                // A char_given token has no control sequence. Use the
                // otherwise invalid category in packed Lua token lists.
                InputToken::Character(82, ch) => (INVALID_CHAR << CHAR_BITS) + ch,
                InputToken::Character(cmd, ch) => (cmd << CHAR_BITS) + ch,
                InputToken::Control(name) => {
                    let cs = if name.is_empty() {
                        NULL_CS
                    } else {
                        self.lua_control_sequence(name.as_bytes())
                    };
                    if cs == UNDEFINED_CONTROL_SEQUENCE {
                        return self.overflow("hash size", HASH_SIZE);
                    }
                    CS_TOKEN_FLAG + cs
                }
            };
            let p = self.get_avail();
            self.set_info(p, value);
            self.set_origin(p, self.cur_org);
            self.set_link(p, inserted);
            inserted = p;
        }
        if inserted != NULL {
            self.ins_list(inserted)?;
        }
        Ok(())
    }

    pub(crate) fn call_lua_slot(&mut self, slot: i32) -> R {
        self.run_lua_call("".into(), false, "luafunction", Some(slot), &mut None)
    }

    pub(crate) fn lua_convert(&mut self, c: i32) -> R {
        let org = self.cur_org;
        if c == PDF_VARIABLE {
            for &(name, _, _) in VARIABLES {
                if self.scan_keyword(&name["pdfvariable ".len()..])? {
                    let cs = self.lua_control_sequence(name.as_bytes());
                    self.cur_org = org;
                    self.cur_tok = CS_TOKEN_FLAG + cs;
                    return self.back_input();
                }
            }
            self.print_err("Unknown PDF variable");
            self.help(&["This LuaTeX profile does not implement that PDF variable."]);
            return self.error();
        }
        if c == FUNCTION {
            self.scan_int()?;
            let slot = self.cur_val;
            self.cur_org = org;
            return self.call_lua_slot(slot);
        }
        let mut name = None;
        let source = if c == REVISION {
            Vec::from(&b"0"[..])
        } else {
            // A conversion may be nested in another token list, e.g. an edef.
            let outer = (self.scanner_status, self.warning_index, self.def_ref);
            if c == DIRECT {
                if self.scan_keyword("name")? {
                    let label = self.scan_pdf_text()?;
                    name = Some(String::from_utf8_lossy(&label).into_owned());
                } else {
                    loop {
                        self.get_x_token()?;
                        if self.cur_cmd != SPACER {
                            break;
                        }
                    }
                    let number = self.cur_cmd != LEFT_BRACE;
                    self.back_input()?;
                    if number {
                        self.scan_int()?;
                        name = Some(self.cur_val.to_string());
                    }
                }
            }
            let text = self.scan_pdf_text();
            (self.scanner_status, self.warning_index, self.def_ref) = outer;
            text?.to_vec()
        };
        self.cur_org = org;
        if c != DIRECT {
            let start = self.pool_ptr;
            for byte in source {
                if matches!(byte, b'"' | b'\'' | b'\\' | b'\n' | b'\r' | b'\t') {
                    self.append_byte(b'\\');
                }
                self.append_byte(match byte {
                    b'\n' => b'n',
                    b'\r' => b'r',
                    b'\t' => b't',
                    _ => byte,
                });
            }
            let tail = self.str_toks(start);
            self.set_link(GARBAGE, tail);
            return self.ins_list(self.link(TEMP_HEAD));
        }
        self.run_named_lua(
            String::from_utf8_lossy(&source).into(),
            false,
            name.as_deref().unwrap_or("directlua"),
        )
    }

    pub(crate) fn late_lua(&mut self, p: Ptr) -> R {
        self.expand_write_tokens(self.write_tokens(p))?;
        let expanded = self.def_ref;
        let source = self.token_bytes(expanded);
        self.flush_list(expanded);
        self.run_named_lua(String::from_utf8_lossy(&source).into(), true, "latelua")
    }

    pub(crate) fn lua_define_font(&mut self, u: i32, size: i32) -> R<i32> {
        use std::fmt::Write;
        let (name, area, ext) = (self.cur_name, self.cur_area, self.cur_ext);
        self.pack_cur_name();
        // Encode each filename byte independently. A trailing digit or
        // punctuation in a font specification cannot change the chunk.
        let mut source = String::from("_define_font(\"");
        for b in self.name_of_file.as_bytes() {
            write!(source, "\\{b:03}").unwrap();
        }
        write!(source, "\",{size},{})", self.font_ptr + 1).unwrap();
        let mut result = None;
        #[cfg(feature = "opentype")]
        let request = self.name_of_file.clone();
        self.run_lua_call(source.into(), true, "define_font", None, &mut result)?;
        #[cfg(feature = "opentype")]
        if let Some(CallbackValue::Native(font)) = &result {
            return self.lua_install_font(&request, font);
        }
        let result = result.and_then(CallbackValue::text);
        if result.as_deref() == Some("tfm") {
            // Lua appends .tfm to the full request. TeX splits the
            // filename at a dot, which can belong to the design name.
            let design = match self.str_bytes(ext) {
                b"" | b".tfm" => name,
                suffix => {
                    let bytes = [self.str_bytes(name), suffix].concat();
                    let stem = bytes.strip_suffix(b".tfm").unwrap_or(&bytes);
                    self.new_string(&String::from_utf8_lossy(stem))
                }
            };
            return self.read_font_info(u, design, area, size);
        }
        if let Some(id) = result.and_then(|s| s.parse::<i32>().ok())
            && (0..=self.font_ptr).contains(&id)
        {
            return Ok(id);
        }
        self.print_err("Font not returned by define_font");
        self.help(&["Return a font number or a supported font table from the Lua font callback."]);
        self.error()?;
        Ok(NULL_FONT)
    }

    pub(crate) fn lua_callback(&mut self, slot: u16) -> R<bool> {
        if self.lua.callbacks & slot == 0 {
            return Ok(false);
        }
        let source = match slot {
            START_PAGE_NUMBER => "_dispatch(1)",
            STOP_PAGE_NUMBER => "_dispatch(2)",
            STOP_RUN => "_dispatch(4)",
            FINISH_PDFPAGE => "_dispatch(8,true)",
            PRE_DUMP => "_dispatch(16)",
            _ => unreachable!(),
        };
        self.run_lua(source.into(), true)?;
        Ok(true)
    }

    fn run_lua(&mut self, text: std::sync::Arc<str>, callback: bool) -> R {
        self.run_named_lua(text, callback, "directlua")
    }

    fn run_named_lua(&mut self, text: std::sync::Arc<str>, callback: bool, name: &str) -> R {
        self.run_lua_call(text, callback, name, None, &mut None)
    }

    pub(crate) fn lua_string_callback(&mut self, slot: u16, level: i32) -> R<Option<String>> {
        if self.lua.callbacks & slot == 0 {
            return Ok(None);
        }
        let mut result = None;
        let source = format!("_string_callback({slot},{level})");
        self.run_lua_call(source.into(), true, "callback", None, &mut result)?;
        Ok(result.and_then(CallbackValue::text))
    }

    fn lua_nested_slot(&mut self, slot: i32) -> R {
        use inputs::{Query, Reply};
        use runtime::Step;
        let dialog = self.lua.dialog.as_mut().unwrap();
        if dialog.depth >= 16 {
            return self.overflow("nested Lua scans", 16);
        }
        dialog.depth += 1;
        let mut response = Reply::Invoke(slot);
        loop {
            let dialog = self.lua.dialog.as_mut().unwrap();
            let next = dialog.answer(response).and_then(|_| dialog.next());
            match next {
                Ok(Step::Read(Query::Resume(text))) => {
                    dialog.depth -= 1;
                    let events: Vec<_> = text
                        .iter()
                        .map(|(s, line, literal)| Effect::Text(s.clone(), *line, *literal))
                        .collect();
                    return self.lua_apply_effects(&events, &mut None);
                }
                Ok(Step::Read(query)) => {
                    let mut halt = None;
                    response = match self.lua_query(&query, &mut halt) {
                        Ok(v) => v,
                        Err(_) => {
                            return match halt {
                                Some(e) => Err(e),
                                None => self.fatal_error("Nested Lua query failed"),
                            };
                        }
                    };
                }
                Ok(Step::Done(_)) => return self.fatal_error("Missing nested Lua response"),
                Err(message) => return self.fatal_error(&message),
            }
        }
    }

    fn run_lua_call(
        &mut self,
        text: std::sync::Arc<str>,
        callback: bool,
        name: &str,
        slot: Option<i32>,
        returned: &mut Option<CallbackValue>,
    ) -> R {
        if self.lua.dialog.is_some() {
            if let Some(slot) = slot {
                return self.lua_nested_slot(slot);
            }
            self.print_err("Nested Lua execution during token scanning");
            self.help(&["Finish the current Lua scan before running another Lua command."]);
            return self.error();
        }
        let call = Call {
            slot,
            bare: self.config.lua_bare,
            large_modules: self.config.lua_large_modules,
            name: name.into(),
            text,
            font: self.cur_font(),
            font_max: self.font_ptr,
            horizontal: self.cur_list.mode.abs() == HMODE,
            cat_table: self.equiv(catcodes::SELECT),
            ini: self.config.ini,
            line: self.line,
            epoch: self.config.epoch_seconds,
            callback,
            job: self.job_name_text().into(),
        };
        let mut lua = std::mem::take(&mut self.lua);
        let mut halt = None;
        let result = lua.call_with_host(call, |query, dialog| {
            self.lua.dialog = dialog.take();
            let result = self.lua_query(query, &mut halt);
            *dialog = self.lua.dialog.take();
            result
        });
        self.lua = lua;
        if let Some(halt) = halt {
            return Err(halt);
        }
        let events = match result {
            Ok(events) => events,
            Err(message) => {
                self.print_err("Lua error: ");
                for c in message.chars() {
                    self.print_char(c as i32);
                }
                self.help(&["Check the expanded Lua chunk."]);
                return self.error();
            }
        };
        self.lua_apply_effects(&events, returned)
    }

    fn lua_apply_effects(&mut self, events: &[Effect], returned: &mut Option<CallbackValue>) -> R {
        // Adjacent sprint fragments share a line. A print ends the line
        // only when followed by another fragment in the same invocation.
        let mut fragments: Vec<(bool, String)> = Vec::new();
        let mut newline = false;
        for event in events.iter() {
            match event {
                Effect::Callback(..) | Effect::Bytecode(..) => {}
                Effect::Return(value) => *returned = Some(value.clone()),
                Effect::Insert(_) => {}
                Effect::Primitive(name, cmd, code) => {
                    let cs = self.lua_control_sequence(name.as_bytes());
                    if cs != UNDEFINED_CONTROL_SEQUENCE && self.eq_type(cs) == UNDEFINED_CS {
                        self.geq_define(cs, *cmd, *code);
                    }
                }
                Effect::Macro(name, body, table, global) => {
                    self.lua_text_macro(name, body, *table, *global)?;
                }
                Effect::Binding(name, cmd, operand, global) => {
                    let cs = self.lua_control_sequence(name.as_bytes());
                    if cs == UNDEFINED_CONTROL_SEQUENCE {
                        return self.overflow("hash size", HASH_SIZE);
                    }
                    if *global {
                        self.geq_define(cs, *cmd, *operand);
                    } else {
                        self.eq_define(cs, *cmd, *operand)?;
                    }
                }
                &Effect::CatCode(table, ch, code, global) => {
                    self.lua_set_cat_code(table, ch, code, global)
                }
                &Effect::Register { key, value, global } => {
                    let address = register_address(key);
                    // LuaTeX also promotes implicit assignments when
                    // \globaldefs is positive. An explicit "global" wins.
                    if global || self.global_defs() > 0 {
                        self.geq_word_define(address, value);
                    } else {
                        self.eq_word_define(address, value)?;
                    }
                }
                &Effect::Glyph(font, ch) => {
                    #[cfg(feature = "opentype")]
                    if self.fnt(font).native.is_some() {
                        // The VM accepts only Unicode scalars. Preserve the
                        // source origin and shape adjacent writes as one run.
                        let c = char::from_u32(ch as u32).expect("checked Lua glyph");
                        self.append_native_word(font, c.to_string(), vec![self.cur_org])?;
                        continue;
                    }
                    if ch > 255 {
                        self.print_err("Wide Lua glyph in a TFM font");
                        return self.error();
                    }
                    let p = self.new_character(font, ch)?;
                    if p != NULL {
                        self.tail_append(p);
                    }
                }
                &Effect::Kern(w) => {
                    let p = self.new_kern(w);
                    self.tail_append(p);
                }
                &Effect::Penalty(v) => {
                    let p = self.new_penalty(v);
                    self.tail_append(p);
                }
                &Effect::Glue(w, stretch, shrink) => {
                    let spec = self.new_spec(ZERO_GLUE);
                    self.set_width(spec, w);
                    self.set_stretch(spec, stretch);
                    self.set_shrink(spec, shrink);
                    let p = self.new_glue(spec);
                    self.set_glue_ref_count(spec, NULL);
                    self.tail_append(p);
                }
                Effect::Text(text, line, literal) => {
                    if fragments.last().is_none_or(|(mode, _)| mode != literal) {
                        fragments.push((*literal, String::new()));
                    }
                    let input = &mut fragments.last_mut().unwrap().1;
                    if newline {
                        input.push(' ');
                    }
                    input.push_str(text);
                    newline = *line;
                }
                Effect::Log(text, nl, destination) => {
                    let previous = self.selector;
                    self.selector = previous & *destination;
                    if *nl {
                        self.print_nl("");
                    }
                    for c in text.chars() {
                        self.print_char(c as i32);
                    }
                    self.selector = previous;
                }
            }
        }
        // Printed fragments precede the token stack, even when put_next
        // followed sprint. Each separate put_next prepends a whole list.
        self.lua_insert_tokens(events.iter().filter_map(|event| match event {
            Effect::Insert(t) => Some(t),
            _ => None,
        }))?;
        // Inputs form a stack. The first fragment must be read first.
        for (literal, input) in fragments.into_iter().rev() {
            if input.is_empty() {
                continue;
            }
            if literal {
                let start = self.pool_ptr;
                for byte in input.bytes() {
                    self.append_byte(byte);
                }
                let tail = self.str_toks(start);
                self.set_link(GARBAGE, tail);
                self.ins_list(self.link(TEMP_HEAD))?;
                continue;
            }
            // Read printed characters with the current catcodes, including
            // inside an expansion. There is no physical file or final newline.
            self.begin_file_reading()?;
            self.cur_input.name = SCANNED_TEXT_NAME;
            let start = self.cur_input.start as usize;
            let end = start + input.len();
            if self.buffer.len() < end + 64 {
                self.buffer.resize(end + 64, 0);
            }
            self.buffer[start..end].copy_from_slice(input.as_bytes());
            self.cur_input.loc = start as i32;
            self.cur_input.limit = end as i32 - 1;
            self.first = end as i32;
        }
        Ok(())
    }
}
