//! OpenType MATH data for positioning scripts, accents and extensible glyphs.

use rustybuzz::ttf_parser::{GlyphId, Tag, math};

use crate::face::Scale;
use crate::sfnt::u16_at;
use crate::{Face, Instance};

impl Face {
    /// Read the MATH table in the font's design units.
    pub fn math(&self) -> Option<Math<'_>> {
        let face = self.parsed();
        let mut table = face.tables().math?;
        // The parser supplies zeros for missing constants. A truncated font
        // should not gain a partially invented set of TeX parameters. Version
        // 1 has four 16-bit values, 51 MathValueRecords and a final percentage.
        let data = face.raw_face().table(Tag::from_bytes(b"MATH"))?;
        let offset = usize::from(u16_at(data, 4)?);
        if offset < 10 || offset + 8 + 51 * 4 + 2 > data.len() {
            table.constants = None;
        }
        if table.constants.is_none() && table.glyph_info.is_none() && table.variants.is_none() {
            return None;
        }
        Some(Math {
            table,
            glyph_count: face.number_of_glyphs(),
            scale: None,
        })
    }
}

impl Instance {
    /// Read MATH distances in scaled points. Percentages stay integers.
    /// Font parameters depend only on the size, even with horizontal extension.
    pub fn math(&self) -> Option<Math<'_>> {
        let mut math = self.face.math()?;
        math.scale = Some(self.scale);
        Some(math)
    }

    /// Top attachment for a math glyph, in scaled points. XeTeX halves
    /// the advance in integer design units before scaling a missing entry.
    pub fn math_accent(&self, id: u16) -> Option<i32> {
        if let Some(attachment) = self.math()?.top_accent(id) {
            return Some(attachment);
        }
        let advance = self.face.parsed().glyph_hor_advance(GlyphId(id))?;
        Some(self.scale.y(i64::from(advance / 2)))
    }

    /// Horizontal kern between a base and the first glyph of its script.
    /// The shift is the distance up or down in scaled points. Evaluate
    /// the facing corners at both ink edges, taking the greater sum.
    pub fn math_script_kern(
        &self,
        id: u16,
        script: &Instance,
        script_id: u16,
        superscript: bool,
        shift: i32,
    ) -> i32 {
        use MathCorner::*;
        let (Some(base), Some(mark)) = (self.face.math(), script.face.math()) else {
            return 0;
        };
        let has_kerns = |m: &Math<'_>| {
            m.table
                .glyph_info
                .and_then(|info| info.kern_infos)
                .is_some()
        };
        if (!has_kerns(&base) && !has_kerns(&mark)) || self.size <= 0 || script.size <= 0 {
            return 0;
        }
        let face = self.face.parsed();
        let (Some(b), Some(s)) = (
            crate::face::bounds(&face, GlyphId(id)),
            crate::face::bounds(&script.face.parsed(), GlyphId(script_id)),
        ) else {
            return 0;
        };
        // XeTeX quantizes the shift in base design units. The ratio of
        // type sizes converts heights and kerns between the two tables.
        let ratio = script.size as f32 / self.size as f32;
        let offset = (shift as f32 * f32::from(face.units_per_em()) / self.size as f32).trunc();
        let (right, left, base_edge, script_edge, rise) = if superscript {
            (TopRight, BottomLeft, b.y_max, s.y_min, offset)
        } else {
            (BottomRight, TopLeft, b.y_min, s.y_max, -offset)
        };
        let sum = |y: f32, script_y: f32| {
            let a = base.kern(id, right, y as i32).unwrap_or(0);
            let b = mark.kern(script_id, left, script_y as i32).unwrap_or(0);
            a as f32 + ratio * b as f32
        };
        let base_edge = f32::from(base_edge);
        let script_edge = f32::from(script_edge);
        let at_base = sum(base_edge, (base_edge - rise) / ratio);
        let at_script = sum(rise + script_edge * ratio, script_edge);
        self.scale.y(at_base.max(at_script) as i64)
    }
}

/// A borrowed view of a font's MATH table. All lengths in a query use
/// the same units, including the height supplied to [Math::kern].
/// Measurements use the base values without device or variation adjustments.
pub struct Math<'a> {
    table: math::Table<'a>,
    glyph_count: u16,
    scale: Option<Scale>,
}

/// The corner of a base or script glyph at which to look up a kern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathCorner {
    TopRight,
    TopLeft,
    BottomRight,
    BottomLeft,
}

/// Direction of growth for a stretchable glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathAxis {
    Horizontal,
    Vertical,
}

/// A complete, pre-drawn form of a stretchable glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MathVariant {
    pub id: u16,
    /// Width or height along the chosen axis.
    pub advance: i32,
}

/// Recipe for an extensible glyph. Parts run left to right or bottom to top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MathAssembly {
    pub italic_correction: i32,
    pub parts: Vec<MathPart>,
}

/// Connector lengths bound the overlap with the previous and next parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MathPart {
    pub id: u16,
    pub start_connector: i32,
    pub end_connector: i32,
    pub full_advance: i32,
    /// This part can be repeated to reach a desired length.
    pub extender: bool,
}

// Keep the field names and the corresponding XeTeX parameter order together.
// Two unsigned heights precede the signed MathValueRecords. The three
// percentage fields are the only values that do not scale with the font.
macro_rules! constants {
    ($($field:ident),* $(,)?) => {
        /// Named MathConstants in OpenType table order.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct MathConstants {
            pub script_percent_scale_down: i32,
            pub script_script_percent_scale_down: i32,
            pub delimited_sub_formula_min_height: i32,
            pub display_operator_min_height: i32,
            $(pub $field: i32,)*
            pub radical_degree_bottom_raise_percent: i32,
        }

        impl MathConstants {
            /// XeTeX font parameters 9 through 65. The first entry is the
            /// final parameter number. Use [Instance::math] for scaled values.
            pub fn dimensions(&self) -> [i32; 57] {
                [
                    65,
                    self.script_percent_scale_down,
                    self.script_script_percent_scale_down,
                    self.delimited_sub_formula_min_height,
                    self.display_operator_min_height,
                    $(self.$field,)*
                    self.radical_degree_bottom_raise_percent,
                ]
            }
        }

        impl Math<'_> {
            /// Font-wide measurements and script scaling percentages.
            pub fn constants(&self) -> Option<MathConstants> {
                let c = self.table.constants?;
                Some(MathConstants {
                    script_percent_scale_down: c.script_percent_scale_down().into(),
                    script_script_percent_scale_down: c.script_script_percent_scale_down().into(),
                    delimited_sub_formula_min_height: self.length(c.delimited_sub_formula_min_height()),
                    display_operator_min_height: self.length(c.display_operator_min_height()),
                    $($field: self.length(c.$field().value),)*
                    radical_degree_bottom_raise_percent: c.radical_degree_bottom_raise_percent().into(),
                })
            }
        }
    }
}

constants! {
    math_leading,
    axis_height,
    accent_base_height,
    flattened_accent_base_height,
    subscript_shift_down,
    subscript_top_max,
    subscript_baseline_drop_min,
    superscript_shift_up,
    superscript_shift_up_cramped,
    superscript_bottom_min,
    superscript_baseline_drop_max,
    sub_superscript_gap_min,
    superscript_bottom_max_with_subscript,
    space_after_script,
    upper_limit_gap_min,
    upper_limit_baseline_rise_min,
    lower_limit_gap_min,
    lower_limit_baseline_drop_min,
    stack_top_shift_up,
    stack_top_display_style_shift_up,
    stack_bottom_shift_down,
    stack_bottom_display_style_shift_down,
    stack_gap_min,
    stack_display_style_gap_min,
    stretch_stack_top_shift_up,
    stretch_stack_bottom_shift_down,
    stretch_stack_gap_above_min,
    stretch_stack_gap_below_min,
    fraction_numerator_shift_up,
    fraction_numerator_display_style_shift_up,
    fraction_denominator_shift_down,
    fraction_denominator_display_style_shift_down,
    fraction_numerator_gap_min,
    fraction_num_display_style_gap_min,
    fraction_rule_thickness,
    fraction_denominator_gap_min,
    fraction_denom_display_style_gap_min,
    skewed_fraction_horizontal_gap,
    skewed_fraction_vertical_gap,
    overbar_vertical_gap,
    overbar_rule_thickness,
    overbar_extra_ascender,
    underbar_vertical_gap,
    underbar_rule_thickness,
    underbar_extra_descender,
    radical_vertical_gap,
    radical_display_style_vertical_gap,
    radical_rule_thickness,
    radical_extra_ascender,
    radical_kern_before_degree,
    radical_kern_after_degree,
}

impl<'a> Math<'a> {
    fn length(&self, units: impl Into<i32>) -> i32 {
        let units = units.into();
        self.scale.map_or(units, |scale| scale.y(units.into()))
    }

    fn glyph(&self, id: u16) -> Option<GlyphId> {
        (id < self.glyph_count).then_some(GlyphId(id))
    }

    /// Italic correction specified by the math designer, independent of ink bounds.
    pub fn italic_correction(&self, id: u16) -> Option<i32> {
        let values = self.table.glyph_info?.italic_corrections?;
        Some(self.length(values.get(self.glyph(id)?)?.value))
    }

    /// Attachment point measured from the glyph origin. A missing entry
    /// allows the caller to fall back to half the advance.
    pub fn top_accent(&self, id: u16) -> Option<i32> {
        let values = self.table.glyph_info?.top_accent_attachments?;
        Some(self.length(values.get(self.glyph(id)?)?.value))
    }

    /// Whether to use the full ink box when positioning scripts.
    pub fn is_extended_shape(&self, id: u16) -> bool {
        id < self.glyph_count
            && self
                .table
                .glyph_info
                .and_then(|info| info.extended_shapes)
                .is_some_and(|coverage| coverage.contains(GlyphId(id)))
    }

    /// Horizontal adjustment at a height relative to the glyph baseline.
    /// Each correction height starts a new range, including the height itself.
    pub fn kern(&self, id: u16, corner: MathCorner, height: i32) -> Option<i32> {
        let info = self.table.glyph_info?.kern_infos?.get(self.glyph(id)?)?;
        let kern = match corner {
            MathCorner::TopRight => info.top_right,
            MathCorner::TopLeft => info.top_left,
            MathCorner::BottomRight => info.bottom_right,
            MathCorner::BottomLeft => info.bottom_left,
        }?;
        let (mut low, mut high) = (0, kern.count());
        while low < high {
            let mid = low + (high - low) / 2;
            if self.length(kern.height(mid)?.value) <= height {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        Some(self.length(kern.kern(low)?.value))
    }

    fn construction(&self, id: u16, axis: MathAxis) -> Option<math::GlyphConstruction<'a>> {
        let variants = self.table.variants?;
        let constructions = match axis {
            MathAxis::Horizontal => variants.horizontal_constructions,
            MathAxis::Vertical => variants.vertical_constructions,
        };
        constructions.get(self.glyph(id)?)
    }

    /// Forms in the font's order, normally smallest first.
    pub fn variants(&self, id: u16, axis: MathAxis) -> Vec<MathVariant> {
        let Some(construction) = self.construction(id, axis) else {
            return Vec::new();
        };
        construction
            .variants
            .into_iter()
            .filter(|v| v.variant_glyph.0 < self.glyph_count)
            .map(|v| MathVariant {
                id: v.variant_glyph.0,
                advance: self.length(v.advance_measurement),
            })
            .collect()
    }

    /// Smallest permitted overlap of two adjacent parts along either axis.
    pub fn min_connector_overlap(&self) -> Option<i32> {
        Some(self.length(self.table.variants?.min_connector_overlap))
    }

    /// An assembly is usable only if all its component glyphs exist.
    pub fn assembly(&self, id: u16, axis: MathAxis) -> Option<MathAssembly> {
        let assembly = self.construction(id, axis)?.assembly?;
        let mut parts = Vec::new();
        for part in assembly.parts {
            parts.push(MathPart {
                id: self.glyph(part.glyph_id.0)?.0,
                start_connector: self.length(part.start_connector_length),
                end_connector: self.length(part.end_connector_length),
                full_advance: self.length(part.full_advance),
                extender: part.part_flags.extender(),
            });
        }
        (!parts.is_empty()).then(|| MathAssembly {
            italic_correction: self.length(assembly.italics_correction.value),
            parts,
        })
    }
}
