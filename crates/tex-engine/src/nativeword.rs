//! Shaping and XDV output of native words. One word is one directional run.

use std::sync::Arc;
use tex_opentype::{Direction, Glyph};

use crate::constants::*;
use crate::state::*;

mod linebreak;
pub(crate) use linebreak::BreakStyle;

/// The whatsit subtype between language changes and the PDF extensions.
pub(crate) const NATIVE_WORD: i32 = 5;
/// Header, width, depth, height, index in the table of native words.
pub(crate) const WORD_SIZE: i32 = 5;
pub(crate) const INDEX: i32 = 4;

const XDV_NATIVE_FONT_DEF: i32 = 252;
const XDV_GLYPHS: i32 = 253;
const XDV_TEXT_AND_GLYPHS: i32 = 254;

impl NativeWord {
    /// An empty source string is a glyph number, with no text to shape.
    pub(crate) fn is_shaped(&self) -> bool {
        !self.is_math && !self.text.is_empty()
    }
}

impl Engine {
    /// A glyph selected by number or by a math atom is never ligated with
    /// adjacent text. Only the math atom carries a logical character.
    pub(crate) fn single_native_glyph(
        &mut self,
        f: i32,
        c: Option<char>,
        id: u16,
        origin: u32,
    ) -> Ptr {
        let word = NativeWord {
            is_math: c.is_some(),
            font: f,
            text: c.map(|c| c.to_string()).unwrap_or_default().into(),
            origins: Arc::from([origin]),
            glyphs: Arc::from([Glyph {
                id,
                x: 0,
                y: 0,
                cluster: 0,
            }]),
        };
        let index = self.native_words.push(Arc::new(word));
        let p = self.get_node(WORD_SIZE);
        self.set_type(p, WHATSIT_NODE);
        self.set_subtype(p, NATIVE_WORD);
        self.set_link(p, NULL);
        self.set_info(p + INDEX, index as i32);
        self.set_link(p + INDEX, NULL);
        self.set_origin(p, origin);
        p
    }

    pub(crate) fn insert_native_glyph(&mut self) -> R {
        match self.cur_list.mode.abs() {
            VMODE => {
                self.back_input()?;
                return self.new_graf(true);
            }
            HMODE => {}
            _ => return self.report_illegal_case(),
        }
        let origin = self.cur_org;
        let f = self.cur_font();
        let Some(font) = self.fnt(f).native.clone() else {
            self.print_err("Cannot use ");
            self.print_esc("XeTeXglyph");
            self.print_s(" with ");
            self.slow_print(self.fnt(f).name);
            self.print_s("; not a native platform font");
            self.help(&[]);
            return self.error();
        };
        self.scan_bounded_int(
            i32::from(u16::MAX),
            "Bad glyph number",
            "A glyph number must be between 0 and 65535.",
        )?;
        let id = self.cur_val as u16;
        let p = self.single_native_glyph(f, None, id, origin);
        let (height, depth) = if self.use_glyph_metrics() > 0 {
            let glyph = font.glyph(id);
            (glyph.height, glyph.depth)
        } else {
            let metrics = font.metrics();
            (metrics.ascent, metrics.descent)
        };
        self.set_width(p, font.glyph_advance(id));
        self.set_height(p, height);
        self.set_depth(p, depth);
        self.tail_append(p);
        Ok(())
    }

    pub(crate) fn native_word(&self, p: Ptr) -> Option<&Arc<NativeWord>> {
        if self.is_char_node(p) || self.type_(p) != WHATSIT_NODE || self.subtype(p) != NATIVE_WORD {
            return None;
        }
        self.native_words.get(self.info(p + INDEX) as usize)
    }

    /// Copies share the shaped data but have distinct slots. Extending a
    /// word after unboxing cannot change another box or an earlier snapshot.
    pub(crate) fn copy_native_word(&mut self, source: Ptr, copy: Ptr) {
        if let Some(word) = self.native_word(source).cloned() {
            let index = self.native_words.push(word);
            self.set_info(copy + INDEX, index as i32);
        }
    }

    pub(crate) fn append_native_word(&mut self, f: i32, text: String, origins: Vec<u32>) -> R {
        if self.cur_list.mode != HMODE || !self.unicode_line_breaks {
            return self.append_native_part(f, text, origins);
        }
        // Discover opportunities before shaping. Do not create a penalty
        // at the end of a run, even when another run can join it later.
        let breaks = self.line_break_style.opportunities(&text);
        if breaks.is_empty() {
            return self.append_native_part(f, text, origins);
        }
        let (mut byte, mut scalar) = (0, 0);
        for offset in breaks.into_iter().chain([text.len()]) {
            let part = &text[byte..offset];
            let end = scalar + part.chars().count();
            self.append_native_part(f, part.to_owned(), origins[scalar..end].to_vec())?;
            if offset != text.len() {
                let penalty = self.linebreak_penalty();
                let skip = self.glue_par(XETEX_LINEBREAK_SKIP_CODE);
                if penalty != 0 || skip == ZERO_GLUE {
                    let p = self.new_penalty(penalty);
                    self.tail_append(p);
                }
                if skip != ZERO_GLUE {
                    let p = self.new_param_glue(XETEX_LINEBREAK_SKIP_CODE);
                    self.tail_append(p);
                }
            }
            (byte, scalar) = (offset, end);
        }
        Ok(())
    }

    fn append_native_part(&mut self, f: i32, mut text: String, mut origins: Vec<u32>) -> R {
        // A group boundary or an assignment can interrupt scanning without
        // contributing any nodes. Kern and ligature formation continue.
        let tail = self.cur_list.tail;
        let previous = self
            .native_word(tail)
            .filter(|word| word.is_shaped() && word.font == f && self.link(tail + INDEX) == NULL);
        let replace = previous.is_some();
        let prefix = previous.map_or(0, |word| word.text.len());
        if let Some(previous) = previous {
            text.insert_str(0, &previous.text);
            origins.splice(0..0, previous.origins.iter().copied());
        }
        let p =
            self.shape_native_word(if replace { tail } else { NULL }, f, text, origins, prefix)?;
        if !replace {
            self.tail_append(p);
        }
        if self.cur_list.mode == HMODE && !self.unicode_line_breaks {
            let breaks = self.native_dash_breaks(p);
            if !breaks.is_empty() {
                self.cur_list.tail = self.split_native_word(p, &breaks, false)?;
            }
        }
        Ok(())
    }

    /// Literal hyphens permit a break without inserting another glyph.
    fn native_dash_breaks(&self, p: Ptr) -> Vec<(usize, usize)> {
        let mut breaks = Vec::new();
        if let Some(word) = self.native_word(p) {
            let font = self.fnt(word.font);
            let mapping = font
                .native
                .as_ref()
                .and_then(|f| f.options().mapping.as_deref());
            let dashes = self.dash_break_state() > 0;
            let mut chars = word.text.char_indices().enumerate().peekable();
            while let Some((i, (byte, c))) = chars.next() {
                let mut end = (i + 1, byte + c.len_utf8());
                let dash = if c == '-'
                    && mapping == Some("tex-text")
                    && chars.next_if(|(_, (_, c))| *c == '-').is_some()
                {
                    // Mapping contracts two or three source scalars to a dash.
                    let em = chars.next_if(|(_, (_, c))| *c == '-').is_some();
                    let extra = if em { 2 } else { 1 };
                    end = (end.0 + extra, end.1 + extra);
                    if em { '—' } else { '–' }
                } else {
                    c
                };
                if dash as i32 == font.hyphen_char || (dashes && matches!(dash, '–' | '—')) {
                    breaks.push(end);
                }
            }
        }
        breaks
    }

    /// Keep later text out of the no-break replacement of a discretionary.
    /// The spare half of the index word is normally NULL.
    pub(crate) fn end_native_replacement(&mut self, p: Ptr) {
        if self.native_word(p).is_some() {
            self.set_link(p + INDEX, 1);
        }
    }

    /// Shape a run in its own slot. Replacing a node keeps its links and
    /// origins on other copies. Only newly read text can give warnings.
    fn shape_native_word(
        &mut self,
        mut p: Ptr,
        f: i32,
        text: String,
        origins: Vec<u32>,
        prefix: usize,
    ) -> R<Ptr> {
        let Some(font) = self.fnt(f).native.clone() else {
            return self.confusion("native font");
        };
        if origins.len() > usize::from(u16::MAX) {
            return self.overflow("native word length", i32::from(u16::MAX));
        }
        let shaped = font.shape(&text, Direction::Auto);
        if shaped.glyphs.len() > usize::from(u16::MAX) {
            return self.overflow("native glyph count", i32::from(u16::MAX));
        }
        if self.tracing_lost_chars() > 0 {
            for glyph in &shaped.glyphs {
                let offset = glyph.cluster as usize;
                if glyph.id == 0
                    && offset >= prefix
                    && let Some(c) = text.get(offset..).and_then(|s| s.chars().next())
                {
                    if font.private_glyph(c).is_none() {
                        self.missing_native_character(f, c)?;
                    }
                }
            }
        }
        // LuaTeX uses the actual shaped characters for a line's box. In
        // XeTeX the font-wide ascent and descent remain the default.
        let (height, depth) =
            if self.config.program != Program::XeTex || self.use_glyph_metrics() > 0 {
                font.word_extents(&shaped.glyphs)
            } else {
                let metrics = font.metrics();
                (metrics.ascent, metrics.descent)
            };
        let first = origins[0];
        let word = Arc::new(NativeWord {
            is_math: false,
            font: f,
            text: text.into(),
            origins: origins.into(),
            glyphs: shaped.glyphs.into(),
        });
        if p != NULL {
            let index = self.info(p + INDEX) as usize;
            let Some(slot) = self.native_words.get_mut(index) else {
                return self.confusion("native word");
            };
            *slot = word;
        } else {
            p = self.get_node(WORD_SIZE);
            self.set_type(p, WHATSIT_NODE);
            self.set_subtype(p, NATIVE_WORD);
            self.set_link(p, NULL);
            let index = self.native_words.push(word);
            self.set_info(p + INDEX, index as i32);
            self.set_link(p + INDEX, NULL);
        }
        self.set_origin(p, first);
        self.set_width(p, shaped.width);
        self.set_height(p, height);
        self.set_depth(p, depth);
        Ok(p)
    }

    pub(crate) fn native_hyphen(&mut self, font: i32, origin: u32) -> R<Ptr> {
        let Some(c) = char::from_u32(self.fnt(font).hyphen_char as u32) else {
            return Ok(NULL);
        };
        self.shape_native_word(NULL, font, c.to_string(), vec![origin], 0)
    }

    /// A break can cut a ligature. Each point holds a scalar index for the
    /// source positions and a byte index for slicing the unshaped text.
    pub(crate) fn split_native_word(
        &mut self,
        p: Ptr,
        breaks: &[(usize, usize)],
        insert_hyphen: bool,
    ) -> R<Ptr> {
        let Some(word) = self.native_word(p).cloned() else {
            return self.confusion("native word");
        };
        let after = self.link(p);
        let mut tail = NULL;
        let (mut start, mut byte) = (0, 0);
        let end = (word.origins.len(), word.text.len());
        for (i, &(stop, offset)) in breaks.iter().chain([&end]).enumerate() {
            if start == stop {
                break;
            }
            let part = self.shape_native_word(
                if tail == NULL { p } else { NULL },
                word.font,
                word.text[byte..offset].to_owned(),
                word.origins[start..stop].to_vec(),
                usize::MAX,
            )?;
            if tail != NULL {
                self.set_link(tail, part);
            }
            tail = part;
            if i < breaks.len() {
                let disc = self.new_disc();
                if insert_hyphen {
                    let hyphen = self.native_hyphen(word.font, 0)?;
                    self.set_pre_break(disc, hyphen);
                }
                self.set_link(tail, disc);
                tail = disc;
            }
            (start, byte) = (stop, offset);
        }
        self.set_link(tail, after);
        Ok(tail)
    }

    /// Now the line is known. Shape the text that survived the break as
    /// one run, restoring kerning and ligatures across unused breaks.
    pub(crate) fn join_native_word(&mut self, p: Ptr) -> R {
        let Some(word) = self.native_word(p).filter(|w| w.is_shaped()) else {
            return Ok(());
        };
        if self.link(p + INDEX) != NULL {
            return Ok(());
        }
        let font = word.font;
        let mut last = p;
        let mut text = String::new();
        let mut origins = Vec::new();
        loop {
            let mut next = self.link(last);
            if next != NULL
                && !self.is_char_node(next)
                && self.type_(next) == DISC_NODE
                && self.replace_count(next) <= 1
            {
                next = self.link(next);
            }
            if next == NULL {
                break;
            }
            let Some(part) = self
                .native_word(next)
                .filter(|w| w.is_shaped() && w.font == font)
            else {
                break;
            };
            if last == p {
                text.push_str(&word.text);
                origins.extend_from_slice(&word.origins);
            }
            text.push_str(&part.text);
            origins.extend_from_slice(&part.origins);
            last = next;
        }
        if last != p {
            self.shape_native_word(p, font, text, origins, usize::MAX)?;
            let first = self.link(p);
            self.set_link(p, self.link(last));
            self.set_link(last, NULL);
            self.flush_node_list(first);
        }
        Ok(())
    }

    fn missing_native_character(&mut self, f: i32, c: char) -> R {
        let importance = self.tracing_lost_chars();
        let online = self.tracing_online();
        if importance > 2 {
            self.print_err("Missing character: There is no ");
        } else {
            if importance > 1 {
                self.set_int_par(TRACING_ONLINE_CODE, 1);
            }
            self.begin_diagnostic();
            self.print_nl("Missing character: There is no ");
        }
        self.print_character(c as i32);
        self.print_s(&format!(" (U+{:04X}) in font ", c as u32));
        let name = String::from_utf8_lossy(self.str_bytes(self.fnt(f).name)).into_owned();
        for ch in name.trim_matches('"').chars() {
            self.print_character(ch as i32);
        }
        if importance > 2 {
            self.help(&[]);
            self.error()
        } else {
            self.print_s("!");
            self.end_diagnostic(false);
            self.set_int_par(TRACING_ONLINE_CODE, online);
            Ok(())
        }
    }

    fn xdv_two(&mut self, value: u16) {
        for byte in value.to_be_bytes() {
            self.dvi_out(i32::from(byte));
        }
    }

    /// XDV 7 identifies a font by file, collection index and optional
    /// transforms. The same definition is repeated in the postamble.
    pub(crate) fn xdv_font_def(&mut self, f: i32, font: &NativeFont) {
        let options = font.options();
        let mut flags = if options.vertical { 0x0100 } else { 0 };
        let fields = [
            (0x0200, options.color.map(i32::from_be_bytes)),
            (0x1000, (options.extend != UNITY).then_some(options.extend)),
            (0x2000, (options.slant != 0).then_some(options.slant)),
            (0x4000, (font.embolden() != 0).then_some(font.embolden())),
        ];
        for (bit, value) in fields {
            if value.is_some() {
                flags |= bit;
            }
        }
        self.dvi_out(XDV_NATIVE_FONT_DEF);
        self.dvi_four(f - FONT_BASE - 1);
        self.dvi_four(font.size());
        self.xdv_two(flags);
        self.dvi_out(font.path.len() as i32);
        for byte in font.path.bytes() {
            self.dvi_out(i32::from(byte));
        }
        self.dvi_four(font.face().index() as i32);
        for (_, value) in fields {
            if let Some(value) = value {
                self.dvi_four(value);
            }
        }
    }

    pub(crate) fn xdv_glyphs(&mut self, width: i32, word: &NativeWord) -> R {
        if word.is_shaped() && self.generate_actual_text() > 0 {
            let Some(font) = self.fnt(word.font).native.clone() else {
                return self.confusion("native font");
            };
            let text = font.mapped_text(&word.text);
            let Ok(count) = u16::try_from(text.encode_utf16().count()) else {
                return self.overflow("XDV text length", i32::from(u16::MAX));
            };
            self.dvi_out(XDV_TEXT_AND_GLYPHS);
            self.xdv_two(count);
            for unit in text.encode_utf16() {
                self.xdv_two(unit);
            }
        } else {
            self.dvi_out(XDV_GLYPHS);
        }
        self.dvi_four(width);
        self.xdv_two(word.glyphs.len() as u16);
        for glyph in word.glyphs.iter() {
            self.dvi_four(glyph.x);
            self.dvi_four(glyph.y);
        }
        for glyph in word.glyphs.iter() {
            self.xdv_two(glyph.id);
        }
        Ok(())
    }
}
