//! Native math characters are glyphs, independent of word shaping and
//! ligatures. Preserve the logical scalar when a larger variant is used.

use crate::constants::*;
use crate::mathbuild::{BOTTOM_ACCENT, FIXED_ACCENT};
use crate::state::*;
use tex_opentype::{MathAssembly, MathAxis};

/// Parts run left to right or bottom to top. Repeat all extenders equally,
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
    fn math_glyph_at(&self, p: Ptr) -> Option<(&NativeFont, u16)> {
        if p == NULL {
            return None;
        }
        let word = self.native_word(p)?;
        if !word.is_math || word.glyphs.len() != 1 {
            return None;
        }
        Some((self.fnt(word.font).native.as_deref()?, word.glyphs[0].id))
    }

    pub(crate) fn native_script_kern(
        &self,
        base: Ptr,
        script: Ptr,
        superscript: bool,
        shift: Scaled,
    ) -> Scaled {
        let Some((font, id)) = self.math_glyph_at(base) else {
            return 0;
        };
        if self.type_(script) != HLIST_NODE {
            return 0;
        }
        let mut p = self.list_ptr(script);
        while p != NULL && !self.is_char_node(p) && matches!(self.type_(p), KERN_NODE | GLUE_NODE) {
            p = self.link(p);
        }
        let Some((other, glyph)) = self.math_glyph_at(p) else {
            return 0;
        };
        font.math_script_kern(id, other, glyph, superscript, shift)
    }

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
        let origin = self.origin(self.accent_chr(q));
        let bottom = self.subtype(q) & BOTTOM_ACCENT != 0;
        let p = self.list_ptr(nucleus);
        let base = (!bottom && p != NULL && self.link(p) == NULL)
            .then(|| self.math_glyph_at(p))
            .flatten()
            .and_then(|(font, id)| font.math_accent(id))
            .unwrap_or_else(|| self.half(width));
        if self.subtype(q) & FIXED_ACCENT == 0
            && let Some(table) = font.math()
        {
            let original = id;
            let mut wider = width > 0;
            for variant in table.variants(id, MathAxis::Horizontal) {
                if variant.advance <= width {
                    id = variant.id;
                }
                if variant.advance >= width {
                    wider = false;
                    break;
                }
            }
            if wider
                && let Some(recipe) = table.assembly(original, MathAxis::Horizontal)
                && let Some(minimum) = table.min_connector_overlap()
                && let Some(row) =
                    self.glyph_assembly(f, origin, &recipe, minimum, width, MathAxis::Horizontal)
            {
                // Keep the row's advance and glue settings inside the
                // zero-width accent box.
                let b = self.new_null_box();
                self.set_list_ptr(b, row);
                self.set_height(b, self.height(row));
                self.set_depth(b, self.depth(row));
                return Some((b, base - self.half(self.width(row))));
            }
        }
        let mark = font
            .math_accent(id)
            .unwrap_or_else(|| self.half(font.glyph(id).width));
        let glyph = self.math_glyph(f, c, id, origin);
        let b = self.new_null_box();
        self.set_list_ptr(b, glyph);
        // Clamp the side facing the nucleus to the baseline. Retain a
        // negative extent on the outside when the mark crosses the line.
        let height = self.height(glyph);
        let depth = self.depth(glyph);
        self.set_height(b, if bottom { height.max(0) } else { height });
        self.set_depth(b, if bottom { depth } else { depth.max(0) });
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
        let constants = self.math_constants(self.family_font(family, self.cur_size))?;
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

    /// Pack using the measured widths or vertical ink extents. Between
    /// pieces negative glue starts at full overlap and stretches to the
    /// minimum permitted by the connectors.
    fn glyph_assembly(
        &mut self,
        f: i32,
        origin: u32,
        assembly: &MathAssembly,
        minimum: Scaled,
        required: Scaled,
        axis: MathAxis,
    ) -> Option<Ptr> {
        let repeats = extender_count(assembly, minimum, required)?;
        let font = self.fnt(f).native.as_ref()?;
        let vertical = axis == MathAxis::Vertical;
        let mut pieces = Vec::new();
        let (mut natural, mut stretch) = (0i64, 0i64);
        let mut connector = 0;
        let parts = &assembly.parts;
        for i in 0..parts.len() {
            // The vertical list is packed top down, reversing both the
            // part order and the role of each pair of connectors.
            let (part, start, end) = if vertical {
                let p = parts[parts.len() - 1 - i];
                (p, p.end_connector, p.start_connector)
            } else {
                let p = parts[i];
                (p, p.start_connector, p.end_connector)
            };
            let metric = font.glyph(part.id);
            let advance = if vertical {
                i64::from(metric.height) + i64::from(metric.depth)
            } else {
                i64::from(metric.width)
            };
            let count = if part.extender { repeats } else { 1 };
            for _ in 0..count {
                let overlap = start.min(connector);
                let extra = (overlap - minimum).max(0);
                natural += advance - i64::from(overlap);
                stretch += i64::from(extra);
                pieces.push((part.id, metric, overlap, extra));
                connector = end;
            }
        }
        let add = (i64::from(required) - natural).clamp(0, stretch);
        let extent = natural + add;
        if !(1..=i64::from(MAX_DIMEN)).contains(&extent) {
            return None;
        }
        let b = self.new_null_box();
        if vertical {
            self.set_type(b, VLIST_NODE);
            self.set_height(b, extent as Scaled);
            self.set_width(b, pieces[0].1.width);
        } else {
            self.set_width(b, extent as Scaled);
            // In XeTeX the leading piece establishes only the advance.
            // The following pieces supply the row's height and depth.
            for (_, metric, _, _) in pieces.iter().skip(1) {
                self.set_height(b, self.height(b).max(metric.height));
                self.set_depth(b, self.depth(b).max(metric.depth));
            }
        }
        if add > 0 {
            self.set_glue_sign(b, STRETCHING);
            self.set_glue_set(b, add as f64 / stretch as f64);
        }
        let mut tail = NULL;
        for (id, metric, overlap, extra) in pieces {
            let glyph = self.single_native_glyph(f, None, id, origin);
            self.set_height(glyph, metric.height);
            self.set_depth(glyph, metric.depth);
            self.set_width(glyph, if vertical { 0 } else { metric.width });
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
        if family == 0 && c == '\0' {
            return None;
        }
        let f = self.family_font(family, size);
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
                && let Some(b) = self.glyph_assembly(
                    f,
                    self.origin(d),
                    &recipe,
                    minimum,
                    required,
                    MathAxis::Vertical,
                )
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
