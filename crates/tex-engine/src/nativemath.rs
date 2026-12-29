//! Native math characters are glyphs, independent of word shaping and
//! ligatures. Preserve the logical scalar when a larger variant is used.

use crate::constants::*;
use crate::nativeword::{INDEX, NATIVE_WORD, WORD_SIZE};
use crate::state::*;
use std::sync::Arc;
use tex_opentype::{Glyph, MathAxis};

impl NativeFont {
    /// Script fonts often use the ssty feature for alternate digit and
    /// letter shapes. Apply substitutions before computing the metrics.
    pub(crate) fn math_glyph_id(&self, c: char) -> u16 {
        if !self.options().features.is_empty() {
            let mut bytes = [0; 4];
            let text = c.encode_utf8(&mut bytes);
            let run = self.shape(text, tex_opentype::Direction::LeftToRight);
            if let [glyph] = run.glyphs.as_slice() {
                return glyph.id;
            }
        }
        self.glyph_of(c)
    }
}

impl Engine {
    pub(crate) fn math_constants(&self, f: i32) -> Option<tex_opentype::MathConstants> {
        self.fnt(f).native.as_ref()?.math()?.constants()
    }

    pub(crate) fn math_glyph(&mut self, f: i32, c: char, id: u16, origin: u32) -> Ptr {
        let metric = self
            .fnt(f)
            .native
            .as_ref()
            .expect("native math font")
            .glyph(id);
        let word = NativeWord {
            is_math: true,
            font: f,
            text: c.to_string().into(),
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
        self.set_width(p, metric.width);
        self.set_height(p, metric.height);
        self.set_depth(p, metric.depth);
        p
    }

    /// Pick the widest accent fitting the nucleus, unless the request is
    /// fixed. Use the two font-provided attachments when available.
    pub(crate) fn native_accent(
        &mut self,
        q: Ptr,
        f: i32,
        code: i32,
        nucleus: Ptr,
    ) -> Option<(Ptr, Scaled)> {
        let c = char::from_u32(code as u32)?;
        let font = self.fnt(f).native.clone()?;
        let mut id = font.math_glyph_id(c);
        let width = self.width(nucleus);
        if self.subtype(q) == NORMAL
            && let Some(table) = font.math()
        {
            for variant in table.variants(id, MathAxis::Horizontal) {
                if variant.advance > width {
                    break;
                }
                id = variant.id;
            }
        }
        let mark = font
            .math()
            .and_then(|m| m.top_accent(id))
            .unwrap_or_else(|| self.half(font.glyph(id).width));
        let p = self.list_ptr(nucleus);
        let base = (p != NULL && self.link(p) == NULL)
            .then(|| self.native_word(p))
            .flatten()
            .filter(|word| word.is_math && word.glyphs.len() == 1)
            .and_then(|word| {
                self.fnt(word.font)
                    .native
                    .as_ref()?
                    .math()?
                    .top_accent(word.glyphs[0].id)
            })
            .unwrap_or_else(|| self.half(width));
        let glyph = self.math_glyph(f, c, id, self.origin(self.accent_chr(q)));
        let b = self.new_null_box();
        self.set_list_ptr(b, glyph);
        self.set_height(b, self.height(glyph));
        // A combining mark's lower ink edge can be well above the
        // baseline. Its negative depth must not lower the mark in a vbox.
        self.set_depth(b, self.depth(glyph).max(0));
        self.set_width(glyph, 0);
        Some((b, base - mark))
    }

    /// The rule at the top of a radical is aligned with the vinculum.
    /// Return the clearance and rule thickness separately from the full
    /// height of the selected glyph.
    pub(crate) fn native_radical(
        &mut self,
        d: Ptr,
        total: Scaled,
    ) -> Option<(Ptr, Scaled, Scaled)> {
        let family = self.small_fam(d) & 255;
        if family >= 16 {
            return None;
        }
        let constants = self.math_constants(self.fam_fnt(family + self.cur_size))?;
        let gap = if self.cur_style < TEXT_STYLE {
            constants.radical_display_style_vertical_gap
        } else {
            constants.radical_vertical_gap
        };
        let thickness = constants.radical_rule_thickness;
        let sign = self.native_delimiter(d, self.cur_size, total + gap + thickness)?;
        Some((sign, gap, thickness))
    }

    pub(crate) fn native_delimiter(&mut self, d: Ptr, size: i32, required: Scaled) -> Option<Ptr> {
        let family = self.small_fam(d) & 255;
        let c = char::from_u32((self.small_char(d) | ((self.small_fam(d) >> 8) << 16)) as u32)?;
        if family >= 16 || (family == 0 && c == '\0') {
            return None;
        }
        let f = self.fam_fnt(family + size);
        let font = self.fnt(f).native.as_ref()?;
        let mut id = font.glyph_of(c);
        if id == 0 {
            return None;
        }
        if let Some(math) = font.math() {
            for variant in math.variants(id, MathAxis::Vertical) {
                id = variant.id;
                if variant.advance >= required {
                    break;
                }
            }
        }
        let glyph = self.math_glyph(f, c, id, self.origin(d));
        let b = self.new_null_box();
        self.set_list_ptr(b, glyph);
        self.set_width(b, self.width(glyph));
        // The surrounding box advances the pen. The explicit glyph
        // inside the box has zero XDV advance.
        self.set_width(glyph, 0);
        self.set_height(b, self.height(glyph));
        self.set_depth(b, self.depth(glyph));
        let center = self.half(self.height(b) - self.depth(b)) - self.axis_height(size);
        self.set_shift_amount(b, center);
        Some(b)
    }
}
