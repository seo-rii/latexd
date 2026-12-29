//! Shaping and XDV output of native words. One word is one directional run.

use std::sync::Arc;
use tex_opentype::Direction;

use crate::constants::*;
use crate::state::*;

/// The whatsit subtype between language changes and the PDF extensions.
pub(crate) const NATIVE_WORD: i32 = 5;
/// Header, width, depth, height, index in the table of native words.
pub(crate) const WORD_SIZE: i32 = 5;
pub(crate) const INDEX: i32 = 4;

const XDV_NATIVE_FONT_DEF: i32 = 252;
const XDV_GLYPHS: i32 = 253;
const XDV_TEXT_AND_GLYPHS: i32 = 254;

impl Engine {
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

    pub(crate) fn append_native_word(
        &mut self,
        f: i32,
        mut text: String,
        mut origins: Vec<u32>,
    ) -> R {
        let Some(font) = self.fnt(f).native.clone() else {
            return self.confusion("native font");
        };
        // A group boundary or an assignment can interrupt scanning without
        // contributing any nodes. Kern and ligature formation continue.
        let tail = self.cur_list.tail;
        let previous = self
            .native_word(tail)
            .filter(|word| !word.is_math && word.font == f);
        let replace = previous.is_some();
        let prefix = previous.map_or(0, |word| word.text.len());
        if let Some(previous) = previous {
            text.insert_str(0, &previous.text);
            origins.splice(0..0, previous.origins.iter().copied());
        }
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
                    self.missing_native_character(f, c)?;
                }
            }
        }
        let (height, depth) = if self.use_glyph_metrics() > 0 {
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
        if replace {
            let index = self.info(tail + INDEX) as usize;
            let Some(slot) = self.native_words.get_mut(index) else {
                return self.confusion("native word");
            };
            *slot = word;
        } else {
            self.new_whatsit(NATIVE_WORD, WORD_SIZE);
            let index = self.native_words.push(word);
            self.set_info(self.cur_list.tail + INDEX, index as i32);
            self.set_link(self.cur_list.tail + INDEX, NULL);
        }
        let p = self.cur_list.tail;
        self.set_origin(p, first);
        self.set_width(p, shaped.width);
        self.set_height(p, height);
        self.set_depth(p, depth);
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
        if !word.is_math && self.generate_actual_text() > 0 {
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
