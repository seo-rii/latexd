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
