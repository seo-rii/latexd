//! Format files (part 50).
//!
//! A format file holds everything that `\dump` keeps for later jobs. The layout
//! is our own: all numbers have a variable length, small ones take one byte, and
//! tables with many equal entries are run-length coded as in section 1315. The
//! file starts with a description of the table layout and ends with a checksum,
//! so a file of another version of the engine is refused. Source origins are not
//! stored: the files they point to do not belong to the later job.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::constants::*;
use crate::host::Host;
use crate::hyph::TRIE_OP_SIZE;
use crate::pdf::page::LiteralMode;
use crate::pdfstate::{ColorStack, PdfState};
use crate::primitives::primitives_fingerprint;
use crate::state::*;
use crate::strings::EMPTY_STRING;

const MAGIC: &[u8; 8] = b"texfmt\r\n";

/// Only the Unicode layout has a packed pattern alphabet, a native
/// hyphenation length, inter-character tokens and extended math fonts.
/// Keep the byte layout unchanged. Cache keys cover both versions.
const VERSION: i32 = 4;
#[cfg(feature = "luatex")]
const LUA_VERSION: i32 = if cfg!(feature = "opentype") { 17 } else { 16 };
#[cfg(feature = "luatex")]
const LUA_SLOT_MAX: i32 = 65_535;
#[cfg(feature = "luatex")]
const LUA_CHUNK_LIMIT: usize = 4 * 1024 * 1024;
#[cfg(feature = "luatex")]
const LUA_TABLE_LIMIT: usize = 16 * 1024 * 1024;
// The OpenType layout also records the paragraph break mode.
const XETEX_VERSION: i32 = if cfg!(feature = "opentype") { 9 } else { 8 };

fn format_version(unicode: bool) -> i32 {
    if unicode { XETEX_VERSION } else { VERSION }
}

/// 1307: constants that both engines must have in common.
const LAYOUT: [i32; 18] = [
    MEM_BOT,
    HI_BASE,
    HI_MEM_STAT_MAX,
    HASH_BASE,
    HASH_BUCKETS,
    FROZEN_CONTROL_SEQUENCE,
    FROZEN_NULL_FONT,
    UNDEFINED_CONTROL_SEQUENCE,
    LOCAL_BASE,
    TOKS_BASE,
    BOX_BASE,
    CUR_FONT_LOC,
    CAT_CODE_BASE,
    INT_BASE,
    DIMEN_BASE,
    EQTB_SIZE,
    CS_TOKEN_FLAG,
    HYPH_SIZE,
];

/// No table of a valid file is longer than this.
const LENGTH_LIMIT: i32 = 1 << 26;

/// FNV-1a, 64 bits.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |h, &c| {
        (h ^ u64::from(c)).wrapping_mul(0x0100_0000_01B3)
    })
}

/// The end of the character tokens.
const CHAR_LIMIT: i32 = CS_TOKEN_FLAG + 1;

/// Another number for `info` that takes few bytes in a file: small characters of any
/// category get small numbers, and control sequences negative ones.
fn short_token(info: i32) -> i32 {
    match info {
        0..CHAR_LIMIT => (info & CHAR_MASK) << 4 | info >> CHAR_BITS,
        CHAR_LIMIT.. => CS_TOKEN_FLAG - info,
        _ if info < CS_TOKEN_FLAG - i32::MAX => info,
        _ => CS_TOKEN_FLAG - info,
    }
}

/// The inverse of `short_token`.
fn long_token(number: i32) -> i32 {
    match number {
        0..CHAR_LIMIT => (number & 15) << CHAR_BITS | number >> 4,
        _ if number < CS_TOKEN_FLAG - i32::MAX => number,
        _ => CS_TOKEN_FLAG - number,
    }
}

/// Collects the bytes of a format file.
#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    /// Seven bits per byte, low ones first; the high bit means "more follows".
    fn natural(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.bytes.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.bytes.push(value as u8);
    }

    /// `dump_int`: the sign goes to the lowest bit.
    fn int(&mut self, value: i32) {
        self.natural(u64::from(((value << 1) ^ (value >> 31)) as u32));
    }

    fn flag(&mut self, value: bool) {
        self.bytes.push(u8::from(value));
    }

    fn ints(&mut self, values: &[i32]) {
        self.natural(values.len() as u64);
        for &value in values {
            self.int(value);
        }
    }

    /// `dump_wd`: both halves. Links to nearby addresses become short when the
    /// position of the word is given.
    fn word(&mut self, position: i32, word: Word) {
        self.int(word.lh());
        self.int(word.rh().wrapping_sub(position));
    }

    fn blob(&mut self, bytes: &[u8]) {
        self.natural(bytes.len() as u64);
        self.bytes.extend_from_slice(bytes);
    }

    fn eq_entry(&mut self, entry: EqEntry) {
        self.natural(u64::from(entry.kind));
        self.natural(u64::from(entry.level));
        self.int(entry.equiv);
    }

    /// 1315: numbers n, m and n entries stand for n + m entries, the last m of
    /// which repeat the one before.
    fn runs<T: Copy + PartialEq>(&mut self, table: &[T], put: impl Fn(&mut Self, T)) {
        let mut k = 0;
        while k < table.len() {
            // `l` is the first entry that repeats its predecessor.
            let pairs = table[k..].windows(2);
            let l = k + 1 + pairs.take_while(|pair| pair[0] != pair[1]).count();
            let repeated = table[l - 1];
            let m = table[l..].iter().take_while(|&&x| x == repeated).count();
            self.natural((l - k) as u64);
            self.natural(m as u64);
            for &entry in &table[k..l] {
                put(self, entry);
            }
            k = l + m;
        }
    }
}

/// What is wrong with a format file.
type Load<T> = Result<T, &'static str>;

const DAMAGED: &str = "the format file is damaged";

/// 1306: reads the bytes of a format file. All values are checked.
struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn raw(&mut self, length: usize) -> Load<&'a [u8]> {
        let (head, rest) = self.bytes.split_at_checked(length).ok_or(DAMAGED)?;
        self.bytes = rest;
        Ok(head)
    }

    fn natural(&mut self) -> Load<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.bytes.split_first().ok_or(DAMAGED)?;
            self.bytes = rest;
            value |= u64::from(byte & 0x7F) << shift;
            if byte < 0x80 {
                return Ok(value);
            }
        }
        Err(DAMAGED)
    }

    #[inline]
    fn int(&mut self) -> Load<i32> {
        // Nearly every memory word uses only one to three bytes per half.
        // Check the slice once and leave longer and truncated inputs to the
        // full decoder. In particular, do not lose its u32 overflow check.
        let value = match self.bytes {
            &[a, b, c, ..] if c < 128 || b < 128 || a < 128 => {
                let (bytes, n) = if a < 128 {
                    (1, u32::from(a))
                } else if b < 128 {
                    (2, u32::from(a & 127) | u32::from(b) << 7)
                } else {
                    (
                        3,
                        u32::from(a & 127) | u32::from(b & 127) << 7 | u32::from(c) << 14,
                    )
                };
                self.bytes = &self.bytes[bytes..];
                n
            }
            _ => u32::try_from(self.natural()?).map_err(|_| DAMAGED)?,
        };
        Ok((value >> 1) as i32 ^ -((value & 1) as i32))
    }

    /// `undump(low)(high)(x)`
    fn int_in(&mut self, low: i32, high: i32) -> Load<i32> {
        let value = self.int()?;
        if (low..=high).contains(&value) {
            Ok(value)
        } else {
            Err(DAMAGED)
        }
    }

    fn flag(&mut self) -> Load<bool> {
        match self.raw(1)? {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err(DAMAGED),
        }
    }

    fn ints(&mut self) -> Load<Vec<i32>> {
        let length = self.natural()?;
        // Every number has at least one byte.
        if length > self.bytes.len() as u64 {
            return Err(DAMAGED);
        }
        (0..length).map(|_| self.int()).collect()
    }

    fn word(&mut self, position: i32) -> Load<Word> {
        let lh = self.int()?;
        let rh = self.int()?;
        Ok(Word::hh(rh.wrapping_add(position), lh))
    }

    fn blob(&mut self) -> Load<&'a [u8]> {
        let length = usize::try_from(self.natural()?).map_err(|_| DAMAGED)?;
        self.raw(length)
    }

    fn text(&mut self) -> Load<String> {
        String::from_utf8(self.blob()?.to_vec()).map_err(|_| DAMAGED)
    }

    fn eq_entry(&mut self) -> Load<EqEntry> {
        let kind = u16::try_from(self.natural()?).map_err(|_| DAMAGED)?;
        let level = u16::try_from(self.natural()?).map_err(|_| DAMAGED)?;
        let equiv = self.int()?;
        Ok(EqEntry { kind, level, equiv })
    }

    /// 1317: the inverse of `Writer::runs` for a table of `length` entries.
    /// `put(k, count, x)` receives runs of equal entries that start at index k.
    fn runs<T: Copy>(
        &mut self,
        length: usize,
        get: impl Fn(&mut Self) -> Load<T>,
        mut put: impl FnMut(usize, usize, T),
    ) -> Load<()> {
        let mut k = 0;
        while k < length {
            let n = self.natural()?;
            let m = self.natural()?;
            let left = (length - k) as u64;
            if n == 0 || n > left || m > left - n {
                return Err(DAMAGED);
            }
            for _ in 1..n {
                put(k, 1, get(self)?);
                k += 1;
            }
            let count = 1 + m as usize;
            put(k, count, get(self)?);
            k += count;
        }
        Ok(())
    }
}

/// The part of a table between two addresses, the last one excluded.
fn section<T>(table: &[T], from: i32, to: i32) -> &[T] {
    &table[from as usize..to as usize]
}

// Preserve the source accepted by Lua's text loader. The format never
// contains VM pointers or a platform-dependent binary representation.
#[cfg(feature = "luatex")]
fn valid_lua_slots(slots: &BTreeMap<i32, Arc<str>>) -> bool {
    let mut remaining = LUA_TABLE_LIMIT;
    for (&slot, text) in slots {
        if !(0..=LUA_SLOT_MAX).contains(&slot) || text.len() > LUA_CHUNK_LIMIT.min(remaining) {
            return false;
        }
        remaining -= text.len();
    }
    true
}

#[cfg(feature = "luatex")]
fn decode_lua_slots(file: &mut Reader) -> Load<BTreeMap<i32, Arc<str>>> {
    let mut slots = BTreeMap::new();
    let mut next = 0;
    let mut remaining = LUA_TABLE_LIMIT;
    for _ in 0..file.int_in(0, LUA_SLOT_MAX + 1)? {
        let slot = file.int_in(next, LUA_SLOT_MAX)?;
        next = slot + 1;
        let bytes = file.blob()?;
        if bytes.len() > LUA_CHUNK_LIMIT.min(remaining) {
            return Err(DAMAGED);
        }
        remaining -= bytes.len();
        let text = std::str::from_utf8(bytes).map_err(|_| DAMAGED)?;
        slots.insert(slot, Arc::from(text));
    }
    Ok(slots)
}

impl Engine {
    /// 1302. The file is also added to `outputs`.
    pub fn dump_format(&mut self) -> R<Vec<u8>> {
        // 1304
        if self.save_ptr != 0 {
            self.print_err("You can't dump inside a group");
            self.help(&["`{...\\dump}' is a no-no."]);
            // 93
            if self.interaction == ERROR_STOP_MODE {
                self.interaction = SCROLL_MODE;
            }
            if self.log_opened {
                self.error()?;
            }
            self.history = FATAL_ERROR_STOP;
            return self.jump_out();
        }
        #[cfg(feature = "opentype")]
        if self.fonts.iter().any(|font| font.native.is_some()) {
            self.print_err("Can't \\dump a format with native fonts or font-mappings");
            self.help(&["Load native fonts after reading the format."]);
            self.error()?;
            self.history = FATAL_ERROR_STOP;
            return self.jump_out();
        }
        #[cfg(feature = "luatex")]
        if !self.lua.local_slots.is_empty() {
            self.print_err("Cannot dump Lua closures with private state");
            self.help(&["Use lua.setbytecode with a function compiled from load(text)."]);
            self.error()?;
            self.history = FATAL_ERROR_STOP;
            return self.jump_out();
        }
        #[cfg(feature = "luatex")]
        if self.config.program == Program::LuaTex && !valid_lua_slots(&self.lua.bytecode) {
            self.print_err("Can't \\dump invalid or oversized Lua slots");
            self.help(&["Check the slot numbers and the size of the Lua chunks."]);
            self.error()?;
            self.history = FATAL_ERROR_STOP;
            return self.jump_out();
        }
        let name = self.start_format_file();
        self.report_memory();
        self.report_fonts();
        self.report_hyphenation()?;
        let bytes = self.encode_format();
        // 1326
        self.set_int_par(TRACING_STATS_CODE, 0);
        self.outputs.insert(name, Arc::from(bytes.as_slice()));
        Ok(bytes)
    }

    /// 1328. Returns the name of the file.
    fn start_format_file(&mut self) -> String {
        self.selector = NEW_STRING;
        self.print_s(" (preloaded format=");
        self.print(self.job_name);
        self.print_char(i32::from(b' '));
        self.print_int(self.year());
        self.print_char(i32::from(b'.'));
        self.print_int(self.month());
        self.print_char(i32::from(b'.'));
        self.print_int(self.day());
        self.print_char(i32::from(b')'));
        self.selector = if self.interaction == BATCH_MODE {
            LOG_ONLY
        } else {
            TERM_AND_LOG
        };
        self.format_ident = self.make_string();
        self.pack_job_name(".fmt");
        let file_name = self.name_of_file.clone();
        self.print_nl("Beginning to dump on file ");
        let name = self.make_name_string();
        self.slow_print(name);
        self.flush_string();
        self.print_nl("");
        self.slow_print(self.format_ident);
        file_name
    }

    /// The messages of sections 1309, 1311 and 1318.
    fn report_memory(&mut self) {
        // 1309
        self.print_ln();
        self.print_int(self.str_ptr);
        self.print_s(" strings of total length ");
        self.print_int(self.pool_ptr);
        // 1311: the free nodes are dumped as well.
        let low = self.lo_mem_max - MEM_BOT;
        let high = self.mem_end + 1 - HI_BASE;
        self.var_used = low;
        for size in 0..self.free_nodes.len() {
            let mut p = self.free_nodes[size];
            while p != NULL {
                self.var_used -= size as i32;
                p = self.link(p);
            }
        }
        self.dyn_used = high;
        let mut p = self.avail;
        while p != NULL {
            self.dyn_used -= 1;
            p = self.link(p);
        }
        self.print_ln();
        self.print_int(low + high);
        self.print_s(" memory locations dumped; current usage is ");
        self.print_int(self.var_used);
        self.print_char(i32::from(b'&'));
        self.print_int(self.dyn_used);
        // 1318
        self.cs_count = self.hash_used - HASH_BASE;
        self.print_ln();
        self.print_int(self.cs_count);
        self.print_s(" multiletter control sequences");
    }

    /// The messages of sections 1320 and 1322.
    fn report_fonts(&mut self) {
        for k in NULL_FONT..=self.font_ptr {
            self.print_nl("\\font");
            self.print_esc_num(self.font_id_text(k));
            self.print_char(i32::from(b'='));
            let font = self.fnt(k);
            let (name, area, size, dsize) = (font.name, font.area, font.size, font.dsize);
            self.print_file_name(name, area, EMPTY_STRING);
            if size != dsize {
                self.print_s(" at ");
                self.print_scaled(size);
                self.print_s("pt");
            }
        }
        self.print_ln();
        self.print_int(self.fmem_ptr - 7);
        self.print_s(" words of font info for ");
        self.print_int(self.font_ptr - FONT_BASE);
        self.print_s(" preloaded font");
        if self.font_ptr != FONT_BASE + 1 {
            self.print_char(i32::from(b's'));
        }
    }

    /// The messages of section 1324, and the compression of the patterns.
    fn report_hyphenation(&mut self) -> R {
        self.print_ln();
        self.print_int(self.hyph_exc.count);
        self.print_s(" hyphenation exception");
        if self.hyph_exc.count != 1 {
            self.print_char(i32::from(b's'));
        }
        if self.hyph.trie_not_ready {
            self.init_trie()?;
        }
        self.print_nl("Hyphenation trie of length ");
        self.print_int(self.hyph.trie_max);
        self.print_s(" has ");
        self.print_int(self.hyph.trie_op_ptr);
        self.print_s(" op");
        if self.hyph.trie_op_ptr != 1 {
            self.print_char(i32::from(b's'));
        }
        self.print_s(" out of ");
        self.print_int(TRIE_OP_SIZE);
        for k in (0..=255).rev() {
            let used = self.trie_ops_used(k);
            if used > 0 {
                self.print_nl("  ");
                self.print_int(used);
                self.print_s(" for language ");
                self.print_int(k);
            }
        }
        Ok(())
    }

    /// Everything that a later job needs, in the order of the book.
    fn encode_format(&self) -> Vec<u8> {
        let mut file = Writer::default();
        file.bytes.extend_from_slice(MAGIC);
        let version = format_version(self.unicode);
        #[cfg(feature = "luatex")]
        let version = if self.config.program == Program::LuaTex {
            LUA_VERSION
        } else {
            version
        };
        file.int(version);
        // 1307
        file.ints(&LAYOUT);
        file.flag(self.unicode);
        file.natural(primitives_fingerprint(self.config.program));
        file.flag(self.config.extended);
        file.flag(self.config.eight_bit);
        self.encode_strings(&mut file);
        self.encode_memory(&mut file);
        self.encode_equivalents(&mut file);
        self.encode_character_codes(&mut file);
        self.encode_fonts(&mut file);
        self.encode_hyphenation(&mut file);
        self.encode_pdf(&mut file);
        #[cfg(feature = "luatex")]
        if self.config.program == Program::LuaTex {
            file.int(self.lua.bytecode.len() as i32);
            for (&slot, text) in &self.lua.bytecode {
                file.int(slot);
                file.blob(text.as_bytes());
            }
        }
        // 1326
        file.int(self.interaction);
        file.int(self.format_ident);
        let sum = checksum(&file.bytes);
        file.bytes.extend_from_slice(&sum.to_le_bytes());
        file.bytes
    }

    /// The codes of the characters above 255. Thousands of neighbours have the same ones.
    fn encode_character_codes(&self, file: &mut Writer) {
        let runs = self.char_codes.runs();
        file.natural(runs.len() as u64);
        for (first, length, value) in runs {
            file.int(first);
            file.int(length);
            file.int(value);
        }
        if self.unicode {
            #[cfg(feature = "opentype")]
            // The old flag's values still denote off and strict respectively.
            file.bytes.push(if self.unicode_line_breaks {
                self.line_break_style as u8
            } else {
                0
            });
            file.int(self.char_codes.sparse.len() as i32);
            for &(place, entry) in self.char_codes.sparse.iter() {
                file.int(place);
                file.int(entry.equiv);
            }
            #[cfg(feature = "luatex")]
            if self.config.program == Program::LuaTex {
                let attributes = &self.char_codes.attributes.0;
                file.int(attributes.len() as i32);
                for (&place, entry) in attributes.iter() {
                    file.int(place - crate::luatex::attributes::BASE);
                    file.int(entry.equiv);
                }
                let tables = &self.char_codes.cat_tables.tables;
                file.int(tables.len() as i32);
                for (&number, pages) in tables {
                    file.int(number);
                    file.int(pages.len() as i32);
                    for (&page, codes) in pages.iter() {
                        file.int(page);
                        file.bytes.extend_from_slice(codes.as_slice());
                    }
                }
            }
        }
    }

    fn decode_character_codes(&mut self, file: &mut Reader) -> Load<()> {
        for _ in 0..file.natural()? {
            let run = (file.int()?, file.int()?, file.int()?);
            if !self.char_codes.set_run(run) {
                return Err(DAMAGED);
            }
        }
        if self.unicode {
            use crate::charcodes::{FAMILY_BASE, FAMILY_END, INTER_CHAR_BASE};
            #[cfg(feature = "opentype")]
            {
                use crate::nativeword::BreakStyle;
                let mode = file.raw(1)?[0];
                self.unicode_line_breaks = mode != 0;
                self.line_break_style = match mode {
                    0 | 1 => BreakStyle::Strict,
                    2 => BreakStyle::Kana,
                    3 => BreakStyle::CjkNormal,
                    4 => BreakStyle::Loose,
                    5 => BreakStyle::CjkLoose,
                    _ => return Err(DAMAGED),
                };
            }
            let count = file.int_in(0, FAMILY_END - INTER_CHAR_BASE + 1)?;
            let mut min = INTER_CHAR_BASE;
            for _ in 0..count {
                let place = file.int_in(min, FAMILY_END)?;
                let (kind, equiv) = if place >= FAMILY_BASE {
                    (DATA, file.int_in(NULL_FONT + 1, FONT_MAX)?)
                } else {
                    (CALL, file.int_in(HI_MEM_STAT_MAX + 1, self.mem_end)?)
                };
                self.char_codes.set(
                    place,
                    EqEntry {
                        kind: kind as u16,
                        level: LEVEL_ONE as u16,
                        equiv,
                    },
                );
                min = place + 1;
            }
            #[cfg(feature = "luatex")]
            if self.config.program == Program::LuaTex {
                use crate::luatex::attributes::{BASE, MAX_NUMBER, entry};
                use crate::luatex::catcodes::{PAGE, SELECT};
                let mut first_number = 0;
                for _ in 0..file.int_in(0, MAX_NUMBER + 1)? {
                    let number = file.int_in(first_number, MAX_NUMBER)?;
                    first_number = number + 1;
                    let value = file.int_in(-INFINITY, INFINITY)?;
                    self.char_codes.attributes.set(BASE + number, entry(value));
                }
                let tables = &mut self.char_codes.cat_tables.tables;
                let mut next = 0;
                for _ in 0..file.int_in(0, MAX_REGISTERS)? {
                    let number = file.int_in(next, MAX_REGISTERS - 1)?;
                    next = number + 1;
                    let mut pages = BTreeMap::new();
                    let mut first = 0;
                    for _ in 0..file.int_in(0, NO_CHAR / PAGE)? {
                        let page = file.int_in(first, MAX_CHAR / PAGE)?;
                        first = page + 1;
                        let codes = file.raw(PAGE as usize)?;
                        if codes.iter().any(|&c| i32::from(c) > MAX_CHAR_CODE) {
                            return Err(DAMAGED);
                        }
                        pages.insert(page, Arc::new(codes.try_into().map_err(|_| DAMAGED)?));
                    }
                    tables.insert(number, Arc::new(pages));
                }
                if !self.char_codes.cat_tables.known(self.equiv(SELECT)) {
                    return Err(DAMAGED);
                }
            }
        }
        Ok(())
    }

    /// What the extensions keep. Objects, pages and links belong to one job.
    fn encode_pdf(&self, file: &mut Writer) {
        let pdf = &self.pdf;
        for text in [&pdf.info, &pdf.catalog, &pdf.names, &pdf.trailer] {
            file.blob(text);
        }
        file.natural(pdf.color_stacks.len() as u64);
        for stack in &pdf.color_stacks {
            file.bytes.push(stack.mode as u8);
            file.flag(stack.per_page);
            file.blob(&stack.initial);
            file.blob(&stack.current);
        }
        file.natural(pdf.map_changes.len() as u64);
        for (is_file, mode, text) in &pdf.map_changes {
            file.flag(*is_file);
            file.natural(u64::from(u32::from(*mode)));
            file.blob(text.as_bytes());
        }
        file.natural(pdf.glyph_to_unicode.len() as u64);
        for (name, value) in pdf.glyph_to_unicode.iter() {
            file.blob(name.as_bytes());
            file.blob(value.as_bytes());
        }
    }

    /// 1309
    fn encode_strings(&self, file: &mut Writer) {
        file.int(self.str_ptr);
        for s in 0..self.str_ptr {
            file.int(self.str_length(s));
        }
        file.bytes
            .extend_from_slice(section(self.str_pool.as_slice(), 0, self.pool_ptr));
    }

    /// 1311
    fn encode_memory(&self, file: &mut Writer) {
        let mem = self.mem.as_slice();
        file.int(self.lo_mem_max);
        file.runs(section(mem, MEM_BOT, self.lo_mem_max), |file, word| {
            file.word(0, word)
        });
        file.int(self.mem_end);
        for (p, &word) in (HI_BASE..).zip(section(mem, HI_BASE, self.mem_end + 1)) {
            file.word(p, word.with_lh(short_token(word.lh())));
        }
        file.ints(&self.free_nodes);
        file.int(self.avail);
        file.int(self.var_used);
        file.int(self.dyn_used);
    }

    /// 1313, 1315, 1316, 1318
    fn encode_equivalents(&self, file: &mut Writer) {
        let eqtb = section(self.eqtb.as_slice(), ACTIVE_BASE, EQTB_SIZE + 1);
        file.runs(eqtb, Writer::eq_entry);
        file.int(self.par_loc);
        file.int(self.write_loc);
        let hash = self.hash.as_slice();
        file.int(self.hash_used);
        for entry in section(hash, HASH_BASE, self.hash_used) {
            file.int(entry.text);
        }
        let frozen = section(hash, FROZEN_CONTROL_SEQUENCE, UNDEFINED_CONTROL_SEQUENCE);
        let texts: Vec<i32> = frozen.iter().map(|entry| entry.text).collect();
        file.runs(&texts, Writer::int);
        file.int(self.cs_count);
    }

    /// 1320
    fn encode_fonts(&self, file: &mut Writer) {
        file.int(self.fmem_ptr);
        let font_info = section(self.font_info.as_slice(), 0, self.fmem_ptr);
        file.runs(font_info, |file, word| file.word(0, word));
        file.int(self.font_ptr);
        for font in &self.fonts[..=self.font_ptr as usize] {
            encode_font(file, font);
        }
    }

    /// 1324
    fn encode_hyphenation(&self, file: &mut Writer) {
        let HyphExceptions { word, list, count } = &*self.hyph_exc;
        file.int(*count);
        let entries = || {
            (0..)
                .zip(word.iter().zip(list))
                .filter(|(_, (w, _))| **w != 0)
        };
        file.natural(entries().count() as u64);
        for (k, (&word, &list)) in entries() {
            file.int(k);
            file.int(word);
            file.int(list);
        }
        let HyphTables {
            trie,
            alphabet,
            hyf_distance,
            hyf_num,
            hyf_next,
            op_start,
            trie_max,
            trie_op_ptr,
            trie_not_ready,
            hyph_codes,
        } = &*self.hyph;
        debug_assert!(!trie_not_ready);
        file.int(*trie_max);
        file.int(trie.len() as i32);
        file.runs(trie, |file, word| file.word(0, word));
        file.int(*trie_op_ptr);
        for table in [hyf_distance, hyf_num, hyf_next, op_start] {
            file.ints(table);
        }
        if self.unicode {
            file.ints(alphabet);
        }
        file.natural(hyph_codes.len() as u64);
        for (&language, codes) in hyph_codes {
            file.int(language);
            file.ints(codes);
        }
    }

    /// 1303: an engine in the state in which `bytes` were dumped, ready for the first
    /// line of a job.
    ///
    /// The switches `extended` and `eight_bit` are taken from the format, because the
    /// primitives and the first 256 strings depend on them. A value from 0 to 3 in
    /// `config.interaction` replaces the interaction mode of the format; any other
    /// value keeps it.
    pub fn from_format(
        config: Config,
        host: Option<Box<dyn Host + Send>>,
        bytes: &[u8],
    ) -> Result<Box<Engine>, String> {
        load_format(config, host, bytes).map_err(str::to_owned)
    }

    /// Identifies the format files that this build of the engine can use, for names
    /// in a cache.
    pub fn format_key() -> String {
        let [first, second] = [Program::PdfTex, Program::XeTex].map(primitives_fingerprint);
        format!(
            "{VERSION}-{XETEX_VERSION}-{:08x}",
            first ^ second.rotate_left(1)
        )
    }

    /// 1310
    fn decode_strings(&mut self, file: &mut Reader) -> Load<()> {
        // The one-character strings and the empty string always exist.
        self.str_ptr = file.int_in(EMPTY_STRING + 1, LENGTH_LIMIT)?;
        if self.str_ptr as usize > file.bytes.len() {
            return Err(DAMAGED);
        }
        self.str_start.ensure(self.str_ptr);
        let mut start = 0;
        for s in 1..=self.str_ptr {
            start += file.int_in(0, LENGTH_LIMIT - start)?;
            self.str_start.set(s, start);
        }
        self.pool_ptr = start;
        self.str_pool.ensure(self.pool_ptr);
        for (k, &c) in (0..).zip(file.raw(start as usize)?) {
            self.str_pool.set(k, c);
        }
        self.init_str_ptr = self.str_ptr;
        self.init_pool_ptr = self.pool_ptr;
        Ok(())
    }

    /// 1312
    fn decode_memory(&mut self, file: &mut Reader) -> Load<()> {
        self.lo_mem_max = file.int_in(LO_MEM_STAT_MAX + 1, HI_BASE)?;
        self.mem.ensure(self.lo_mem_max);
        file.runs(
            (self.lo_mem_max - MEM_BOT) as usize,
            |file| file.word(0),
            |k, count, word| {
                if word != Word::ZERO {
                    for p in k..k + count {
                        self.mem.set(MEM_BOT + p as i32, word);
                    }
                }
            },
        )?;
        self.mem_end = file.int_in(HI_MEM_STAT_MAX, MEM_END_MAX - 1)?;
        self.mem.ensure(self.mem_end);
        self.org.ensure(self.mem_end);
        for p in HI_BASE..=self.mem_end {
            let word = file.word(p)?;
            self.mem.set(p, word.with_lh(long_token(word.lh())));
        }
        self.free_nodes = file.ints()?;
        let is_low = |p: &Ptr| *p == NULL || (MEM_BOT..self.lo_mem_max).contains(p);
        if !self.free_nodes.iter().all(is_low) {
            return Err(DAMAGED);
        }
        self.avail = file.int_in(NULL, self.mem_end)?;
        self.var_used = file.int()?;
        self.dyn_used = file.int()?;
        Ok(())
    }

    /// 1314, 1317, 1319
    fn decode_equivalents(&mut self, file: &mut Reader) -> Load<()> {
        file.runs(
            (EQTB_SIZE + 1 - ACTIVE_BASE) as usize,
            Reader::eq_entry,
            |k, count, entry| {
                for p in k..k + count {
                    let p = ACTIVE_BASE + p as i32;
                    if self.eqtb.get(p) != entry {
                        self.eqtb.set(p, entry);
                    }
                }
            },
        )?;
        self.par_loc = file.int_in(HASH_BASE, FROZEN_CONTROL_SEQUENCE)?;
        self.par_token = CS_TOKEN_FLAG + self.par_loc;
        self.write_loc = file.int_in(HASH_BASE, FROZEN_CONTROL_SEQUENCE)?;
        let names = file.int_in(HASH_BASE, FROZEN_CONTROL_SEQUENCE)? - HASH_BASE;
        let last_string = self.str_ptr - 1;
        let texts = (0..names)
            .map(|_| file.int_in(0, last_string))
            .collect::<Load<Vec<i32>>>()?;
        self.rebuild_hash(&texts);
        file.runs(
            (UNDEFINED_CONTROL_SEQUENCE - FROZEN_CONTROL_SEQUENCE) as usize,
            |file| file.int_in(0, last_string),
            |k, count, text| {
                if text != 0 {
                    for p in k..k + count {
                        self.set_cs_text(FROZEN_CONTROL_SEQUENCE + p as i32, text);
                    }
                }
            },
        )?;
        self.cs_count = file.int()?;
        Ok(())
    }

    /// 1321
    fn decode_fonts(&mut self, file: &mut Reader) -> Load<()> {
        self.fmem_ptr = file.int_in(7, LENGTH_LIMIT)?;
        self.font_info.ensure(self.fmem_ptr);
        file.runs(
            self.fmem_ptr as usize,
            |file| file.word(0),
            |k, count, word| {
                if word != Word::ZERO {
                    for p in k..k + count {
                        self.font_info.set(p as i32, word);
                    }
                }
            },
        )?;
        self.font_ptr = file.int_in(FONT_BASE, FONT_MAX)?;
        if self
            .char_codes
            .sparse
            .iter()
            .rev()
            .take_while(|(p, _)| *p >= crate::charcodes::FAMILY_BASE)
            .any(|(_, entry)| entry.equiv > self.font_ptr)
        {
            return Err(DAMAGED);
        }
        let last_string = self.str_ptr - 1;
        let fonts = (NULL_FONT..=self.font_ptr)
            .map(|_| decode_font(file, last_string))
            .collect::<Load<Vec<Font>>>()?;
        self.fonts = Arc::new(fonts);
        Ok(())
    }

    /// 1325
    fn decode_pdf(&mut self, file: &mut Reader) -> Load<()> {
        let mut pdf = PdfState::default();
        for text in [
            &mut pdf.info,
            &mut pdf.catalog,
            &mut pdf.names,
            &mut pdf.trailer,
        ] {
            *text = file.blob()?.to_vec();
        }
        pdf.color_stacks.clear();
        for _ in 0..file.natural()? {
            let mode = match file.raw(1)? {
                [0] => LiteralMode::SetOrigin,
                [1] => LiteralMode::Page,
                [2] => LiteralMode::Direct,
                _ => return Err(DAMAGED),
            };
            pdf.color_stacks.push(ColorStack {
                mode,
                per_page: file.flag()?,
                initial: file.blob()?.into(),
                current: file.blob()?.into(),
                saved: Vec::new(),
            });
        }
        for _ in 0..file.natural()? {
            let is_file = file.flag()?;
            let mode = u32::try_from(file.natural()?).ok().and_then(char::from_u32);
            let text = file.text()?;
            pdf.map_changes.push((is_file, mode.ok_or(DAMAGED)?, text));
        }
        let mut unicode = BTreeMap::new();
        for _ in 0..file.natural()? {
            let name = file.text()?;
            unicode.insert(name, file.text()?);
        }
        pdf.glyph_to_unicode = Arc::new(unicode);
        self.pdf = pdf;
        Ok(())
    }

    fn decode_hyphenation(&mut self, file: &mut Reader) -> Load<()> {
        let count = file.int_in(0, HYPH_SIZE)?;
        let size = HYPH_SIZE as usize + 1;
        let mut exceptions = HyphExceptions {
            word: vec![0; size],
            list: vec![NULL; size],
            count,
        };
        for _ in 0..file.natural()? {
            let k = file.int_in(0, HYPH_SIZE)? as usize;
            exceptions.word[k] = file.int_in(0, self.str_ptr - 1)?;
            exceptions.list[k] = file.int_in(NULL, self.mem_end)?;
        }
        self.hyph_exc = Arc::new(exceptions);

        let trie_max = file.int_in(0, LENGTH_LIMIT)?;
        let mut trie = vec![Word::ZERO; file.int_in(0, LENGTH_LIMIT)? as usize];
        file.runs(
            trie.len(),
            |file| file.word(0),
            |k, count, word| trie[k..k + count].fill(word),
        )?;
        let trie_op_ptr = file.int_in(0, TRIE_OP_SIZE)?;
        let [hyf_distance, hyf_num, hyf_next, op_start] =
            [file.ints()?, file.ints()?, file.ints()?, file.ints()?];
        if op_start.len() != 256 {
            return Err(DAMAGED);
        }
        let alphabet = if self.unicode {
            file.ints()?
        } else {
            Vec::new()
        };
        if alphabet.len() > 65536 - 256
            || alphabet.iter().any(|&c| !(256..=MAX_CHAR).contains(&c))
            || !alphabet.windows(2).all(|w| w[0] < w[1])
            || trie.len() <= 256 + alphabet.len()
        {
            return Err(DAMAGED);
        }
        let mut hyph_codes = BTreeMap::new();
        for _ in 0..file.natural()? {
            let language = file.int_in(0, 255)?;
            let codes = file.ints()?;
            if codes.len() < 256 || (!self.unicode && codes.len() != 256) {
                return Err(DAMAGED);
            }
            let (runs, remainder) = codes[256..].as_chunks::<3>();
            let mut previous = 256;
            for &[start, end, delta] in runs {
                if start < previous
                    || end <= start
                    || end > MAX_CHAR + 1
                    || start.saturating_add(delta) < 0
                    || end.saturating_add(delta) > MAX_CHAR + 1
                {
                    return Err(DAMAGED);
                }
                previous = end;
            }
            if !remainder.is_empty() {
                return Err(DAMAGED);
            }
            hyph_codes.insert(language, codes);
        }
        self.hyph = Arc::new(HyphTables {
            trie,
            alphabet,
            hyf_distance,
            hyf_num,
            hyf_next,
            op_start,
            trie_max,
            trie_op_ptr,
            trie_not_ready: false,
            hyph_codes,
        });
        self.trie_build = None;
        Ok(())
    }
}

/// 1303
fn load_format(
    config: Config,
    host: Option<Box<dyn Host + Send>>,
    bytes: &[u8],
) -> Load<Box<Engine>> {
    const FOREIGN: &str = "the format file was made by another version of the engine";
    // 1308
    let Some((content, sum)) = bytes.split_last_chunk::<8>() else {
        return Err(DAMAGED);
    };
    let mut file = Reader { bytes: content };
    if file.raw(MAGIC.len())? != MAGIC {
        return Err("this is not a format file");
    }
    let version = file.int()?;
    let valid = matches!(version, VERSION | XETEX_VERSION);
    #[cfg(feature = "luatex")]
    let valid = valid || version == LUA_VERSION;
    if !valid {
        return Err(FOREIGN);
    }
    if checksum(content) != u64::from_le_bytes(*sum) {
        return Err(DAMAGED);
    }
    if file.ints()? != LAYOUT {
        return Err(FOREIGN);
    }
    let unicode = file.flag()?;
    let program = match (unicode, version) {
        (false, VERSION) => Program::PdfTex,
        (true, XETEX_VERSION) => Program::XeTex,
        #[cfg(feature = "luatex")]
        (true, LUA_VERSION) => Program::LuaTex,
        _ => return Err(FOREIGN),
    };
    if file.natural()? != primitives_fingerprint(program) {
        return Err(FOREIGN);
    }
    let config = Config {
        program,
        extended: file.flag()?,
        eight_bit: file.flag()?,
        ..config
    };
    let mut engine = Engine::blank(config, host);
    engine.history = FATAL_ERROR_STOP;
    engine.set_initial_values();
    engine.decode_strings(&mut file)?;
    engine.decode_memory(&mut file)?;
    engine.decode_equivalents(&mut file)?;
    engine.decode_character_codes(&mut file)?;
    engine.decode_fonts(&mut file)?;
    engine.decode_hyphenation(&mut file)?;
    engine.decode_pdf(&mut file)?;
    #[cfg(feature = "luatex")]
    if program == Program::LuaTex {
        engine.lua.bytecode = decode_lua_slots(&mut file)?;
    }
    // 1327
    engine.interaction = file.int_in(BATCH_MODE, ERROR_STOP_MODE)?;
    engine.format_ident = file.int_in(0, engine.str_ptr - 1)?;
    if !file.bytes.is_empty() {
        return Err(DAMAGED);
    }
    // The state variable of e-TeX is not inherited from the format.
    engine.set_int_par(TEXXET_STATE_CODE, 0);
    engine.choose_interaction();
    Ok(engine)
}

/// 1322
fn encode_font(file: &mut Writer, font: &Font) {
    let Font {
        check,
        size,
        dsize,
        params,
        name,
        area,
        bc,
        ec,
        glue,
        // A job starts with all fonts unused (551).
        used: _,
        hyphen_char,
        skew_char,
        bchar_label,
        bchar,
        false_bchar,
        char_base,
        width_base,
        height_base,
        depth_base,
        italic_base,
        lig_kern_base,
        kern_base,
        exten_base,
        param_base,
        micro,
        #[cfg(feature = "opentype")]
            native: _,
    } = font;
    file.word(0, *check);
    for value in [
        name,
        area,
        size,
        dsize,
        params,
        bc,
        ec,
        glue,
        hyphen_char,
        skew_char,
        bchar_label,
        bchar,
        false_bchar,
        char_base,
        width_base,
        height_base,
        depth_base,
        italic_base,
        lig_kern_base,
        kern_base,
        exten_base,
        param_base,
    ] {
        file.int(*value);
    }
    file.flag(micro.is_some());
    if let Some(micro) = micro {
        encode_micro(file, micro);
    }
}

/// 1323
fn decode_font(file: &mut Reader, last_string: i32) -> Load<Font> {
    Ok(Font {
        check: file.word(0)?,
        name: file.int_in(0, last_string)?,
        area: file.int_in(0, last_string)?,
        size: file.int()?,
        dsize: file.int()?,
        params: file.int()?,
        bc: file.int_in(0, 255)?,
        ec: file.int_in(0, 255)?,
        glue: file.int_in(NULL, HI_BASE - 1)?,
        hyphen_char: file.int()?,
        skew_char: file.int()?,
        bchar_label: file.int()?,
        bchar: file.int_in(MIN_QUARTERWORD, NON_CHAR)?,
        false_bchar: file.int_in(MIN_QUARTERWORD, NON_CHAR)?,
        char_base: file.int()?,
        width_base: file.int()?,
        height_base: file.int()?,
        depth_base: file.int()?,
        italic_base: file.int()?,
        lig_kern_base: file.int()?,
        kern_base: file.int()?,
        exten_base: file.int()?,
        param_base: file.int()?,
        used: false,
        #[cfg(feature = "opentype")]
        native: None,
        micro: if file.flag()? {
            Some(Arc::new(decode_micro(file)?))
        } else {
            None
        },
    })
}

/// Only the origin of a letterspaced font is kept: like pdfTeX, a format has neither
/// the codes nor the expansion of fonts.
fn encode_micro(file: &mut Writer, micro: &FontMicro) {
    file.int(micro.base_font);
    file.flag(micro.letter_space.is_some());
    file.int(micro.letter_space.unwrap_or(0));
    file.flag(micro.is_copy);
}

fn decode_micro(file: &mut Reader) -> Load<FontMicro> {
    let base_font = file.int()?;
    let (is_spaced, space) = (file.flag()?, file.int()?);
    Ok(FontMicro {
        base_font,
        letter_space: is_spaced.then_some(space),
        is_copy: file.flag()?,
        ..FontMicro::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader(file: &Writer) -> Reader<'_> {
        Reader { bytes: &file.bytes }
    }

    #[cfg(feature = "luatex")]
    #[test]
    fn luatex_format_restores_source_slots_at_both_boundaries() {
        let mut engine = Engine::initex(
            Config {
                program: Program::LuaTex,
                ..Config::default()
            },
            None,
        );
        let slots = BTreeMap::from([
            (0, Arc::<str>::from("return 'λ'")),
            (LUA_SLOT_MAX, Arc::from("return 42")),
        ]);
        engine.lua.bytecode = slots.clone();
        engine.run(r"\dump");
        let bytes = engine
            .outputs
            .values()
            .find(|b| b.starts_with(MAGIC))
            .unwrap();
        let restored = Engine::from_format(Config::default(), None, bytes).unwrap();
        assert_eq!(restored.config.program, Program::LuaTex);
        assert_eq!(restored.lua.bytecode, slots);
    }

    #[cfg(feature = "luatex")]
    #[test]
    fn luatex_rejects_invalid_slot_numbers_lengths_and_sources() {
        let slots = |entries: &[(i32, &[u8])]| {
            let mut file = Writer::default();
            file.int(entries.len() as i32);
            for &(slot, text) in entries {
                file.int(slot);
                file.blob(text);
            }
            file
        };
        for file in [
            slots(&[(-1, b"")]),
            slots(&[(LUA_SLOT_MAX + 1, b"")]),
            slots(&[(1, b""), (1, b"")]),
            slots(&[(2, b""), (0, b"")]),
            slots(&[(5, b"\xff")]),
        ] {
            assert_eq!(decode_lua_slots(&mut reader(&file)), Err(DAMAGED));
        }
        let mut truncated = slots(&[(0, b"return 42")]);
        truncated.bytes.pop();
        assert_eq!(decode_lua_slots(&mut reader(&truncated)), Err(DAMAGED));
        let mut count = Writer::default();
        count.int(LUA_SLOT_MAX + 2);
        assert_eq!(decode_lua_slots(&mut reader(&count)), Err(DAMAGED));

        let text = vec![b' '; LUA_CHUNK_LIMIT + 1];
        let oversized = slots(&[(0, &text)]);
        assert!(matches!(
            decode_lua_slots(&mut reader(&oversized)),
            Err(DAMAGED)
        ));
        let chunk = &text[..LUA_CHUNK_LIMIT];
        let total = slots(&[(0, chunk), (1, chunk), (2, chunk), (3, chunk), (4, b"x")]);
        assert!(matches!(
            decode_lua_slots(&mut reader(&total)),
            Err(DAMAGED)
        ));
    }

    #[test]
    fn token_numbers_are_short_and_unique() {
        let letter = LETTER_TOKEN + i32::from(b'a');
        assert!(short_token(letter) < 1 << 11);
        assert_eq!(short_token(CS_TOKEN_FLAG + 1), -1);
        let limit = CS_TOKEN_FLAG - i32::MAX;
        for info in [
            0,
            letter,
            CS_TOKEN_FLAG,
            CS_TOKEN_FLAG + 1,
            i32::MAX,
            -1,
            limit,
            limit - 1,
            i32::MIN,
        ] {
            assert_eq!(long_token(short_token(info)), info);
            assert_eq!(short_token(long_token(info)), info);
        }
    }

    #[test]
    fn numbers_survive() {
        let ints = [0, 1, -1, 63, 64, -64, -65, 0o70000, i32::MAX, i32::MIN];
        let mut file = Writer::default();
        file.ints(&ints);
        file.natural(u64::MAX);
        file.flag(true);
        let words = [
            Word::ZERO,
            Word(u64::MAX),
            Word::of_gr(-1.5),
            Word::hh(HI_BASE + 1, CS_TOKEN_FLAG),
        ];
        for word in words {
            file.word(HI_BASE, word);
        }
        let mut r = reader(&file);
        assert_eq!(r.ints(), Ok(ints.to_vec()));
        assert_eq!(r.natural(), Ok(u64::MAX));
        assert_eq!(r.flag(), Ok(true));
        for word in words {
            assert_eq!(r.word(HI_BASE), Ok(word));
        }
        assert!(r.bytes.is_empty());
        assert_eq!(r.int(), Err(DAMAGED));
        assert_eq!(r.flag(), Err(DAMAGED));
    }

    #[test]
    fn short_integers_keep_the_next_value_and_reject_truncation() {
        for bits in [6, 13, 20, 27] {
            for value in [(1 << bits) - 1, 1 << bits, -(1 << bits), -(1 << bits) - 1] {
                let mut file = Writer::default();
                file.int(value);
                for end in 0..file.bytes.len() {
                    assert_eq!(
                        Reader {
                            bytes: &file.bytes[..end]
                        }
                        .int(),
                        Err(DAMAGED)
                    );
                }
                assert_eq!(reader(&file).int(), Ok(value));
                file.int(i32::MIN);
                let mut r = reader(&file);
                assert_eq!(r.int(), Ok(value));
                assert_eq!(r.int(), Ok(i32::MIN));
                assert!(r.bytes.is_empty());
            }
        }
        let mut file = Writer::default();
        file.natural(1 << 32);
        assert_eq!(reader(&file).int(), Err(DAMAGED));
    }

    #[test]
    fn small_numbers_and_neighbour_links_are_short() {
        let mut file = Writer::default();
        file.int(63);
        file.int(-64);
        assert_eq!(file.bytes.len(), 2);
        file.word(HI_BASE + 5, Word::hh(HI_BASE + 6, 0));
        assert_eq!(file.bytes.len(), 4);
    }

    #[test]
    fn runs_survive() {
        let tables: [&[i32]; 8] = [
            &[],
            &[5],
            &[5, 5],
            &[1, 2, 3],
            &[1, 2, 2, 2, 3, 3],
            &[4, 4, 4, 1],
            &[1, 1, 2, 2],
            &[0; 1000],
        ];
        for table in tables {
            let mut file = Writer::default();
            file.runs(table, Writer::int);
            let mut copy = vec![-1; table.len()];
            let mut r = reader(&file);
            r.runs(table.len(), Reader::int, |k, count, x| {
                copy[k..k + count].fill(x);
            })
            .unwrap();
            assert_eq!(copy, table);
            assert!(r.bytes.is_empty());
        }
        // 1000 equal entries: n = 1, m = 999 (two bytes) and the entry
        let mut file = Writer::default();
        file.runs(&[0; 1000], Writer::int);
        assert_eq!(file.bytes.len(), 4);
        // The table must have the length that the reader expects.
        let result = reader(&file).runs(999, Reader::int, |_, _, _| ());
        assert_eq!(result, Err(DAMAGED));
    }

    #[test]
    fn fonts_survive() {
        let font = Font {
            check: Word::qqqq(1, 2, 3, 255),
            size: 655360,
            dsize: -5,
            name: 300,
            area: EMPTY_STRING,
            bc: 1,
            ec: 255,
            bchar: NON_CHAR,
            param_base: -1,
            exten_base: 77,
            micro: Some(Arc::new(FontMicro {
                base_font: 1,
                letter_space: Some(-100),
                is_copy: true,
                ..FontMicro::default()
            })),
            ..Font::default()
        };
        let mut file = Writer::default();
        encode_font(&mut file, &font);
        let mut r = reader(&file);
        assert_eq!(decode_font(&mut r, 300).as_ref(), Ok(&font));
        assert!(r.bytes.is_empty());
        assert_eq!(decode_font(&mut reader(&file), 299), Err(DAMAGED));
    }

    #[test]
    fn check_the_pattern_layout_before_reading_either_profile() {
        for program in [Program::PdfTex, Program::XeTex] {
            let mut engine = Engine::initex(
                Config {
                    program,
                    ..Config::default()
                },
                None,
            );
            engine.run(r"\dump");
            let mut bytes = engine
                .outputs
                .values()
                .find(|b| b.starts_with(MAGIC))
                .unwrap()
                .to_vec();
            let unicode = program == Program::XeTex;
            assert_eq!(bytes[MAGIC.len()], (format_version(unicode) * 2) as u8);
            assert!(Engine::from_format(Config::default(), None, &bytes).is_ok());
            // A valid checksum with the other layout's header still has to fail.
            bytes[MAGIC.len()] = (format_version(!unicode) * 2) as u8;
            let n = bytes.len() - 8;
            let sum = checksum(&bytes[..n]);
            bytes[n..].copy_from_slice(&sum.to_le_bytes());
            let error = Engine::from_format(Config::default(), None, &bytes)
                .err()
                .unwrap();
            assert!(error.contains("another version"));
        }
    }

    #[test]
    fn foreign_files_are_refused() {
        let load = |bytes: &[u8]| Engine::from_format(Config::default(), None, bytes).err();
        assert_eq!(load(b"short").as_deref(), Some(DAMAGED));
        let text = load(b"\\input something else");
        assert_eq!(text.as_deref(), Some("this is not a format file"));
        let mut file = Writer::default();
        file.bytes.extend_from_slice(MAGIC);
        file.int(VERSION);
        file.bytes.extend_from_slice(&[0; 8]);
        assert_eq!(load(&file.bytes).as_deref(), Some(DAMAGED));
    }
}
