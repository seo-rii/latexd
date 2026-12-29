//! Native math characters are glyphs, independent of word shaping and
//! ligatures. Preserve the logical scalar when a larger variant is used.

use crate::constants::*;
use crate::state::*;
use tex_opentype::{MathAssembly, MathAxis};

/// The construction runs bottom to top. Repeat all the extenders equally,
/// so that a middle piece (for example the waist of a brace) stays centered.
/// The least overlap gives the greatest possible length for each count.
fn extender_count(assembly: &MathAssembly, minimum: Scaled, required: Scaled) -> Option<usize> {
    let parts = &assembly.parts;
    if minimum < 0
        || parts
            .iter()
            .any(|p| p.full_advance <= 0 || p.start_connector < 0 || p.end_connector < 0)
    {
        return None;
    }
    // The first copy inserts two new joints, while further copies meet
    // their own connector. A zero connector can leave no overlap at all.
    let longest = |with_extenders: bool| {
        let mut end = 0;
        let mut length = 0i64;
        for part in parts.iter().filter(|p| with_extenders || !p.extender) {
            let overlap = minimum.min(end).min(part.start_connector);
            length += i64::from(part.full_advance - overlap);
            end = part.end_connector;
        }
        length
    };
    if longest(false) >= i64::from(required) {
        return Some(0);
    }
    let missing = (i64::from(required) - longest(true)).max(0);
    let mut growth = 0i64;
    let mut extenders = 0;
    for part in parts.iter().filter(|p| p.extender) {
        let overlap = minimum.min(part.start_connector).min(part.end_connector);
        growth += i64::from(part.full_advance - overlap);
        extenders += 1;
    }
    if missing > 0 && growth <= 0 {
        return None;
    }
    let extra = if missing == 0 {
        0
    } else {
        (missing + growth - 1) / growth
    };
    // A malformed or extremely small font could ask for billions of
    // nodes. Bound the expansion before allocating any TeX memory.
    (parts.len() as i64 + extenders * extra <= i64::from(u16::MAX)).then_some(1 + extra as usize)
}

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
        let p = self.single_native_glyph(f, Some(c), id, origin);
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
        if self.type_(sign) == VLIST_NODE {
            // The top piece meets the rule. Keep the total extent as we
            // move the reference point to the underside of the rule.
            self.set_depth(sign, self.height(sign) - thickness);
            self.set_height(sign, thickness);
        }
        Some((sign, gap, thickness))
    }

    /// Variants use their advertised advances, but the packed box uses
    /// the actual ink height and depth of each piece. Between two pieces
    /// negative glue starts at full overlap and stretches to the minimum.
    fn vertical_assembly(
        &mut self,
        f: i32,
        origin: u32,
        assembly: &MathAssembly,
        minimum: Scaled,
        required: Scaled,
    ) -> Option<Ptr> {
        let repeats = extender_count(assembly, minimum, required)?;
        let font = self.fnt(f).native.as_ref()?;
        let mut rows = Vec::new();
        let (mut natural, mut stretch) = (0i64, 0i64);
        let mut connector = 0;
        for part in assembly.parts.iter().rev() {
            let metric = font.glyph(part.id);
            let count = if part.extender { repeats } else { 1 };
            for _ in 0..count {
                let overlap = part.end_connector.min(connector);
                let extra = (overlap - minimum).max(0);
                natural += i64::from(metric.height) + i64::from(metric.depth) - i64::from(overlap);
                stretch += i64::from(extra);
                rows.push((part.id, metric, overlap, extra));
                connector = part.start_connector;
            }
        }
        let add = (i64::from(required) - natural).clamp(0, stretch);
        let height = natural + add;
        if !(1..=i64::from(MAX_DIMEN)).contains(&height) {
            return None;
        }
        let width = rows.first()?.1.width;
        let b = self.new_null_box();
        self.set_type(b, VLIST_NODE);
        self.set_height(b, height as Scaled);
        self.set_width(b, width);
        if add > 0 {
            self.set_glue_sign(b, STRETCHING);
            self.set_glue_set(b, add as f64 / stretch as f64);
        }
        let mut tail = NULL;
        for (id, metric, overlap, extra) in rows {
            let glyph = self.single_native_glyph(f, None, id, origin);
            self.set_height(glyph, metric.height);
            self.set_depth(glyph, metric.depth);
            self.set_width(glyph, 0);
            if tail == NULL {
                self.set_list_ptr(b, glyph);
            } else if overlap == 0 {
                self.set_link(tail, glyph);
            } else {
                let spec = self.new_spec(ZERO_GLUE);
                self.set_width(spec, -overlap);
                self.set_stretch(spec, extra);
                let glue = self.new_glue(spec);
                self.set_glue_ref_count(spec, NULL);
                self.set_link(tail, glue);
                self.set_link(glue, glyph);
            }
            tail = glyph;
        }
        Some(b)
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
            let base = id;
            let mut fits = false;
            for variant in math.variants(id, MathAxis::Vertical) {
                id = variant.id;
                if variant.advance >= required {
                    fits = true;
                    break;
                }
            }
            if !fits
                && required > 0
                && let Some(recipe) = math.assembly(base, MathAxis::Vertical)
                && let Some(minimum) = math.min_connector_overlap()
                && let Some(b) =
                    self.vertical_assembly(f, self.origin(d), &recipe, minimum, required)
            {
                let center = self.half(self.height(b)) - self.axis_height(size);
                self.set_shift_amount(b, center);
                return Some(b);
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
