//! Font data, sizes and the dimensions of individual characters.

use std::sync::Arc;

use rustybuzz::ttf_parser::{self as ttf, GlyphId};

use crate::Options;
use crate::request::fixed;
use crate::shape::Shaper;

/// One face of a font file or collection. Snapshots share the file bytes.
#[derive(Clone, PartialEq)]
pub struct Face {
    data: Arc<[u8]>,
    index: u32,
}

impl Face {
    /// The first face of a file has index zero.
    pub fn new(data: Arc<[u8]>, index: u32) -> Option<Self> {
        // The parser can expose names and outlines even when hmtx runs
        // past the end of the file. A usable native font needs advances.
        ttf::Face::parse(&data, index).ok()?.tables().hmtx?;
        Some(Self { data, index })
    }

    /// The file from which to embed glyphs.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Zero-based index within the file.
    pub fn index(&self) -> u32 {
        self.index
    }

    pub(crate) fn parsed(&self) -> ttf::Face<'_> {
        // The constructor checked this exact slice and index. The bytes never change.
        ttf::Face::parse(&self.data, self.index).expect("validated face")
    }

    /// Number of glyphs, including glyph zero, the missing glyph.
    pub fn glyph_count(&self) -> u16 {
        self.parsed().number_of_glyphs()
    }

    /// PostScript name of a glyph, if the font supplies one.
    pub fn glyph_name(&self, id: u16) -> Option<String> {
        self.parsed().glyph_name(GlyphId(id)).map(str::to_owned)
    }

    /// Index for a PostScript glyph name.
    pub fn glyph_index(&self, name: &str) -> Option<u16> {
        self.parsed().glyph_index_by_name(name).map(|id| id.0)
    }
}

/// Measurements in scaled points, with positive ascent and descent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontMetrics {
    /// The first eight TeX font parameters in order. Slant (index 0) is a
    /// 16.16 ratio. The remaining values are distances.
    pub dimensions: [i32; 8],
    /// Height above the baseline.
    pub ascent: i32,
    /// Depth below the baseline.
    pub descent: i32,
}

/// Measurements of an individual glyph in scaled points.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct GlyphMetrics {
    /// Advance, before inter-glyph spacing or kerning.
    pub width: i32,
    /// Top of the ink above the baseline.
    pub height: i32,
    /// Bottom of the ink below the baseline.
    pub depth: i32,
    /// Distance from the origin to the left edge of the ink.
    pub left: i32,
    /// Distance from the right edge of the ink to the next origin.
    pub right: i32,
    /// Overhang at the right.
    pub italic_correction: i32,
}

type PrivateMap = std::collections::BTreeMap<char, (u16, char)>;

/// A face at a particular size and with a fixed set of shaping options.
#[derive(Clone)]
pub struct Instance {
    pub(crate) face: Face,
    pub(crate) size: i32,
    pub(crate) options: Options,
    pub(crate) shaper: Arc<Shaper>,
    pub(crate) scale: Scale,
    metrics: FontMetrics,
    pub(crate) private: Option<Arc<PrivateMap>>,
}

// The shaping plan is a cache. Extra glyph mappings, like the file,
// face number, size and options, must agree between engine snapshots.
impl PartialEq for Instance {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size
            && self.options == other.options
            && self.face == other.face
            && self.private == other.private
            && self.scale.lua_size == other.scale.lua_size
    }
}

impl std::fmt::Debug for Instance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Instance")
            .field("index", &self.face.index)
            .field("size", &self.size)
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl Instance {
    /// The font size is in scaled points, including any magnification
    /// requested with TeX's `scaled` keyword.
    pub fn new(face: Face, size: i32, options: Options) -> Self {
        Self::build(face, size, options, false)
    }

    /// Scale LuaTeX metrics directly to scaled points. In particular,
    /// 918 units of a 1000-unit em at 10 pt give 601620.48 sp. Rounding
    /// through single precision first would change the height by one sp.
    pub fn new_lua(face: Face, size: i32, options: Options) -> Self {
        Self::build(face, size, options, true)
    }

    fn build(face: Face, size: i32, options: Options, lua: bool) -> Self {
        let parsed = face.parsed();
        let mut scale = Scale::new(&parsed, size, &options);
        if lua {
            scale.lua_size = Some(size);
        }
        let metrics = font_metrics(&parsed, size, &options, &scale);
        let shaper = Arc::new(Shaper::new(&options));
        Self {
            face,
            size,
            options,
            metrics,
            private: None,
            shaper,
            scale,
        }
    }

    /// Assign additional private-use code points to unencoded glyphs. The
    /// second member of each value gives the character to use for extraction.
    /// This requires a horizontal face with a Unicode cmap. Existing
    /// Unicode mappings always belong to the face.
    pub fn with_private_glyphs(
        mut self,
        entries: std::collections::BTreeMap<char, (u16, char)>,
    ) -> Option<Self> {
        let face = self.face.parsed();
        if !entries.is_empty()
            && (self.options.vertical
                || !face
                    .tables()
                    .cmap
                    .is_some_and(|c| c.subtables.into_iter().any(|s| s.is_unicode())))
        {
            return None;
        }
        for (&code, &(index, _)) in &entries {
            if !matches!(code, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}' | '\u{100000}'..='\u{10fffd}')
                || face.glyph_index(code).is_some()
                || index >= face.number_of_glyphs()
            {
                return None;
            }
        }
        self.private = (!entries.is_empty()).then(|| Arc::new(entries));
        Some(self)
    }

    /// A glyph supplied independently of the font's Unicode cmap, together
    /// with the character it represents in extracted text.
    pub fn private_glyph(&self, code: char) -> Option<(u16, char)> {
        self.private.as_ref()?.get(&code).copied()
    }

    /// Additional private-use slots, in character code order.
    pub fn private_codes(&self) -> impl Iterator<Item = char> + '_ {
        self.private.iter().flat_map(|map| map.keys().copied())
    }

    /// Underlying font data.
    pub fn face(&self) -> &Face {
        &self.face
    }

    /// Whether this instance uses the LuaTeX scaling convention.
    pub fn uses_lua_metrics(&self) -> bool {
        self.scale.lua_size.is_some()
    }

    /// Requested size in scaled points.
    pub fn size(&self) -> i32 {
        self.size
    }

    /// Options on the original request.
    pub fn options(&self) -> &Options {
        &self.options
    }

    /// The dimensions computed when this instance was made.
    pub fn metrics(&self) -> FontMetrics {
        self.metrics
    }

    /// Requested letter spacing in scaled points.
    pub fn letter_space(&self) -> i32 {
        spacing(&self.options, self.size)
    }

    /// Additional weight of the strokes for the XDV font definition.
    pub fn embolden(&self) -> i32 {
        (self.options.embolden / 100.0 * f64::from(self.size) + 0.5) as i32
    }

    /// Glyph for a character, or the missing glyph if no mapping exists.
    pub fn glyph_of(&self, c: char) -> u16 {
        self.private_glyph(c).map_or_else(
            || self.face.parsed().glyph_index(c).map_or(0, |id| id.0),
            |g| g.0,
        )
    }

    /// Measure a glyph in isolation. An out-of-range index gives zero dimensions.
    pub fn glyph(&self, id: u16) -> GlyphMetrics {
        self.measure(&self.face.parsed(), id)
    }

    /// Advance of an explicit \XeTeXglyph. It is measured at the type size,
    /// without the extension, slant or letter spacing applied to a shaped run.
    pub fn glyph_advance(&self, id: u16) -> i32 {
        let face = self.face.parsed();
        if id >= face.number_of_glyphs() {
            return 0;
        }
        self.scale
            .y(face.glyph_hor_advance(GlyphId(id)).unwrap_or(0).into())
    }

    /// Height and depth of a positioned run for XeTeX's glyph metrics
    /// setting. The bottom edge is converted before it is negated.
    pub fn word_extents(&self, glyphs: &[crate::Glyph]) -> (i32, i32) {
        let face = self.face.parsed();
        let (mut height, mut depth) = (0, 0);
        for glyph in glyphs {
            if let Some(ink) = bounds(&face, GlyphId(glyph.id)) {
                let top = self.scale.y(ink.y_max.into());
                let bottom = self.scale.y(ink.y_min.into());
                height = height.max(top.saturating_sub(glyph.y));
                depth = depth.max(glyph.y.saturating_sub(bottom));
            }
        }
        (height, depth)
    }

    /// Explicit italic correction of the final glyph. The positive overhang
    /// is rounded independently of the right side bearing in a glyph query.
    pub fn glyph_italic_correction(&self, id: u16) -> i32 {
        let face = self.face.parsed();
        let glyph = GlyphId(id);
        bounds(&face, glyph).map_or(0, |ink| {
            let advance = face.glyph_hor_advance(glyph).unwrap_or_default();
            if self.uses_lua_metrics() {
                return self
                    .scale
                    .x(i64::from(ink.x_max) - i64::from(advance), 0)
                    .max(0);
            }
            let right = self.scale.points(ink.x_max.into()) - self.scale.points(advance.into());
            fixed(f64::from(right * self.scale.extend)).max(0)
        })
    }

    /// A shaped word also contributes the font's letter spacing.
    pub fn word_italic_correction(&self, id: u16) -> i32 {
        self.glyph_italic_correction(id)
            .saturating_add(self.letter_space())
    }

    fn measure(&self, face: &ttf::Face<'_>, id: u16) -> GlyphMetrics {
        if id >= face.number_of_glyphs() {
            return GlyphMetrics::default();
        }
        let glyph = GlyphId(id);
        let scale = &self.scale;
        let advance = face.glyph_hor_advance(glyph).unwrap_or(0);
        let width = scale.x(advance.into(), 0);
        let Some(bbox) = bounds(face, glyph) else {
            return GlyphMetrics {
                width,
                right: width,
                ..GlyphMetrics::default()
            };
        };
        let left = scale.x(bbox.x_min.into(), 0);
        let right = if scale.lua_size.is_some() {
            scale.x(i64::from(advance) - i64::from(bbox.x_max), 0)
        } else {
            fixed(f64::from(
                (scale.points(advance.into()) - scale.points(bbox.x_max.into())) * scale.extend,
            ))
        };
        GlyphMetrics {
            width,
            height: scale.y(bbox.y_max.into()),
            depth: scale.y(-i64::from(bbox.y_min)),
            left,
            right,
            italic_correction: right.saturating_neg().max(0),
        }
    }

    /// TeX character dimensions, using glyph zero for a missing character.
    /// Small overshoots are normalized to the typeface's x-height, cap
    /// height and baseline.
    pub fn character(&self, c: char) -> GlyphMetrics {
        let face = self.face.parsed();
        let id = self
            .private_glyph(c)
            .map_or_else(|| face.glyph_index(c).map_or(0, |id| id.0), |g| g.0);
        let mut metrics = self.measure(&face, id);
        let [_, _, _, _, x, _, _, cap] = self.metrics.dimensions;
        let tolerance = self.size.unsigned_abs() / 25;
        for height in [0, x, cap] {
            if metrics.height.abs_diff(height) <= tolerance {
                metrics.height = height;
            }
        }
        if metrics.depth.unsigned_abs() <= tolerance {
            metrics.depth = 0;
        }
        metrics.italic_correction = metrics
            .italic_correction
            .saturating_add(self.letter_space());
        metrics
    }
}

fn spacing(options: &Options, size: i32) -> i32 {
    (options.letter_space / 100.0 * f64::from(size)) as i32
}

/// CFF control points may be fractional. XeTeX rounds them toward the
/// lower design unit, even on the negative side of the baseline. Keep the
/// outline coordinates until then, as the integer box truncates toward zero.
#[derive(Default)]
struct CffBounds {
    x: Extent,
    y: Extent,
}

/// CFF positions are cumulative sums of relative coordinates. A fixed
/// tolerance loses small genuine fractions on short paths and leaves
/// rounding errors on outlines with thousands of points.
struct Extent {
    lo: f32,
    hi: f32,
    squares: f32,
}

impl Default for Extent {
    fn default() -> Self {
        Self {
            lo: f32::INFINITY,
            hi: f32::NEG_INFINITY,
            squares: 0.0,
        }
    }
}

impl Extent {
    fn add(&mut self, v: f32) {
        self.lo = self.lo.min(v);
        self.hi = self.hi.max(v);
        self.squares += v * v;
    }
    fn units(&self) -> (i16, i16) {
        // Estimate RMS error for rounding to the nearest float at each
        // addition, with errors distributed over one unit of precision.
        let error = f32::EPSILON * (self.squares / 12.0).sqrt();
        let unit = |v: f32| (v + error.min(0.25)).floor() as i16;
        (unit(self.lo), unit(self.hi))
    }
}

impl CffBounds {
    fn rect(&self) -> Option<ttf::Rect> {
        let (x_min, x_max) = self.x.units();
        let (y_min, y_max) = self.y.units();
        (x_min <= x_max && y_min <= y_max).then_some(ttf::Rect {
            x_min,
            y_min,
            x_max,
            y_max,
        })
    }
}

impl ttf::OutlineBuilder for CffBounds {
    fn move_to(&mut self, x: f32, y: f32) {
        self.line_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.x.add(x);
        self.y.add(y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.line_to(x1, y1);
        self.line_to(x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.line_to(x1, y1);
        self.line_to(x2, y2);
        self.line_to(x, y);
    }
    fn close(&mut self) {}
}

pub(crate) fn bounds(face: &ttf::Face<'_>, glyph: GlyphId) -> Option<ttf::Rect> {
    if face.tables().cff.is_none() && face.tables().cff2.is_none() {
        return face.glyph_bounding_box(glyph);
    }
    let mut bounds = CffBounds::default();
    face.outline_glyph(glyph, &mut bounds)?;
    bounds.rect()
}

fn font_metrics(face: &ttf::Face<'_>, size: i32, options: &Options, scale: &Scale) -> FontMetrics {
    let advance = scale.advance(
        face,
        face.glyph_index(' ').unwrap_or(GlyphId(0)),
        options.vertical,
    );
    let space = advance.saturating_add(spacing(options, size));
    let cap = |c| bounds(face, face.glyph_index(c)?).map(|b| b.y_max);
    let tables = face.tables();
    let (asc, desc) = if let Some(os2) = tables.os2.filter(|os2| os2.use_typographic_metrics()) {
        (os2.typographic_ascender(), os2.typographic_descender())
    } else {
        (tables.hhea.ascender, tables.hhea.descender)
    };
    let ascent = scale.y(asc.into()).max(0);
    let descent = scale.y(i64::from(desc)).saturating_neg().max(0);
    // Some fonts declare OS/2 version 5 but omit its final optical-size
    // fields. The height fields from version 2 are still available.
    let os2_height = |offset| {
        let table = face.raw_face().table(ttf::Tag::from_bytes(b"OS/2"))?;
        if crate::sfnt::u16_at(table, 0)? < 2 {
            return None;
        }
        crate::sfnt::i16_at(table, offset)
    };
    let x = face
        .x_height()
        .or_else(|| os2_height(86))
        .filter(|&v| v != 0)
        .or_else(|| cap('x'))
        .filter(|&v| v != 0)
        .map_or(ascent / 2, |v| scale.y(v.into()));
    let h = face
        .capital_height()
        .or_else(|| os2_height(88))
        .filter(|&v| v != 0)
        .or_else(|| cap('X'))
        .filter(|&v| v != 0)
        .map_or(ascent, |v| scale.y(v.into()));
    let angle = f64::from(face.italic_angle()).to_radians();
    let natural = fixed(-angle.tan());
    let slant =
        fixed(f64::from(scale.slant) + f64::from(natural) / 65536.0 * f64::from(scale.extend));
    FontMetrics {
        dimensions: [slant, space, space / 2, space / 3, x, size, space / 3, h],
        ascent,
        descent,
    }
}

/// XeTeX scales a position once, after summing the advances in font units.
/// Both the product and the quotient are single precision. Lua uses
/// the original scaled-point size and double precision instead.
#[derive(Clone, Copy)]
pub(crate) struct Scale {
    lua_size: Option<i32>,
    points: f32,
    upem: f32,
    extend: f32,
    slant: f32,
}

impl Scale {
    pub fn new(face: &ttf::Face<'_>, size: i32, options: &Options) -> Self {
        Self {
            lua_size: None,
            points: size as f32 / 65536.0,
            upem: f32::from(face.units_per_em()),
            extend: options.factor("extend=", options.extend),
            slant: options.factor("slant=", options.slant),
        }
    }

    fn points(&self, units: i64) -> f32 {
        units as f32 * self.points / self.upem
    }

    pub fn x(&self, x: i64, y: i64) -> i32 {
        if let Some(size) = self.lua_size {
            let units = x as f64 * f64::from(self.extend) + y as f64 * f64::from(self.slant);
            return (units * f64::from(size) / f64::from(self.upem)).round() as i32;
        }
        fixed(f64::from(
            self.points(x) * self.extend + self.points(y) * self.slant,
        ))
    }

    pub fn y(&self, units: i64) -> i32 {
        if let Some(size) = self.lua_size {
            return (units as f64 * f64::from(size) / f64::from(self.upem)).round() as i32;
        }
        fixed(f64::from(self.points(units)))
    }

    fn advance(&self, face: &ttf::Face<'_>, glyph: GlyphId, vertical: bool) -> i32 {
        let units = if vertical {
            face.glyph_ver_advance(glyph).unwrap_or(face.units_per_em())
        } else {
            face.glyph_hor_advance(glyph).unwrap_or(0)
        };
        self.x(units.into(), 0)
    }
}

#[cfg(test)]
mod tests {
    use super::{CffBounds, ttf::OutlineBuilder};

    #[test]
    fn cff_uses_all_control_points_and_rounds_negative_fractions_down() {
        let mut bounds = CffBounds::default();
        bounds.move_to(8.999985, 22.0);
        bounds.curve_to(24.5, -212.33333, 506.0, 130.0, 102.0, 540.3333);
        let rect = bounds.rect().unwrap();
        assert_eq!((rect.x_min, rect.x_max), (9, 506));
        assert_eq!((rect.y_min, rect.y_max), (-213, 540));
    }
}
