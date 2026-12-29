//! Layout of one directional run in scaled points.

use crate::{Instance, Options};
use rustybuzz::{self as hb, ttf_parser::Tag};
use std::sync::OnceLock;

/// Direction of a run. Vertical fonts advance from top to bottom.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Direction {
    /// Infer horizontal direction from the script of the run.
    #[default]
    Auto,
    /// Force a left-to-right run.
    LeftToRight,
    /// Force a right-to-left run.
    RightToLeft,
}

/// A glyph in visual order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    /// Index into the face.
    pub id: u16,
    /// Offset from the start of the run along the baseline.
    pub x: i32,
    /// Offset below the baseline.
    pub y: i32,
    /// Byte offset of the start of the source cluster in the input string.
    pub cluster: u32,
}

/// Advance and glyph positions of a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shaped {
    /// Total advance, including letter spacing.
    pub width: i32,
    /// Glyphs in visual order.
    pub glyphs: Vec<Glyph>,
}

/// A font instance has fixed features and language. Retain the first shape
/// plan so that input text cannot grow the cache without bound.
pub(crate) struct Shaper {
    features: Vec<hb::Feature>,
    script: Option<hb::Script>,
    language: Option<hb::Language>,
    first: OnceLock<(hb::Direction, hb::Script, hb::ShapePlan)>,
}

impl Shaper {
    pub fn new(options: &Options) -> Self {
        let features = options
            .features
            .iter()
            .map(|(tag, value)| hb::Feature::new(Tag::from_bytes(&tag.0), *value, ..))
            .collect();
        let script = options
            .script
            .and_then(|s| hb::Script::from_iso15924_tag(Tag::from_bytes(&s.0)));
        let language = options
            .language
            .as_deref()
            .and_then(|s| s.trim().parse().ok());
        Self {
            features,
            script,
            language,
            first: OnceLock::new(),
        }
    }

    fn run(&self, face: &hb::Face<'_>, mut buffer: hb::UnicodeBuffer) -> hb::GlyphBuffer {
        if let Some(script) = self.script {
            buffer.set_script(script);
        }
        if let Some(language) = &self.language {
            buffer.set_language(language.clone());
        }
        buffer.guess_segment_properties();
        let direction = buffer.direction();
        let script = buffer.script();
        let make_plan = || {
            hb::ShapePlan::new(
                face,
                direction,
                Some(script),
                self.language.as_ref(),
                &self.features,
            )
        };
        let (dir, tag, plan) = self.first.get_or_init(|| (direction, script, make_plan()));
        if (*dir, *tag) == (direction, script) {
            hb::shape_with_plan(face, plan, buffer)
        } else {
            hb::shape_with_plan(face, &make_plan(), buffer)
        }
    }
}

impl Instance {
    /// Shapes one directional run. Split mixed-direction text into runs
    /// before calling this. Supply the text in logical order even for RTL.
    pub fn shape(&self, text: &str, direction: Direction) -> Shaped {
        if text.is_empty() {
            return Shaped::default();
        }
        let face = hb::Face::from_face(self.face.parsed());
        let mut buffer = hb::UnicodeBuffer::new();
        if self.options.mapping.as_deref() == Some("tex-text") {
            tex_text(&mut buffer, text);
        } else {
            buffer.push_str(text);
        }
        let vertical = self.options.vertical;
        if vertical {
            buffer.set_direction(hb::Direction::TopToBottom);
        } else {
            match direction {
                Direction::LeftToRight => buffer.set_direction(hb::Direction::LeftToRight),
                Direction::RightToLeft => buffer.set_direction(hb::Direction::RightToLeft),
                Direction::Auto => {}
            }
        }
        let shaped = self.shaper.run(&face, buffer);
        let mut glyphs = Vec::with_capacity(shaped.len());
        let mut x = 0i64;
        let mut y = 0i64;
        let mut extra = 0i32;
        let spacing = self.letter_space();
        for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
            let (advance, dx, dy) = if vertical {
                // XDV expresses even vertical runs along the local baseline.
                let advance = if pos.y_advance == 0 {
                    0
                } else {
                    face.glyph_ver_advance(hb::ttf_parser::GlyphId(info.glyph_id as u16))
                        .map_or(i64::from(face.units_per_em()), i64::from)
                };
                (advance, 0, 0)
            } else {
                (
                    i64::from(pos.x_advance),
                    i64::from(pos.x_offset),
                    i64::from(pos.y_offset),
                )
            };
            if advance != 0 && !glyphs.is_empty() {
                extra = extra.saturating_add(spacing);
            }
            glyphs.push(Glyph {
                id: info.glyph_id as u16,
                x: self.scale.x(x + dx, y + dy).saturating_add(extra),
                y: self.scale.y(-y - dy),
                cluster: info.cluster,
            });
            x += advance;
            if !vertical {
                y += i64::from(pos.y_advance);
            }
        }
        Shaped {
            width: self.scale.x(x, y).saturating_add(extra),
            glyphs,
        }
    }
}

/// Apply the punctuation mapping while retaining the byte offset of the
/// first character of each substitution.
fn tex_text(buffer: &mut hb::UnicodeBuffer, text: &str) {
    let mut chars = text.char_indices().peekable();
    while let Some((offset, ch)) = chars.next() {
        let mut follows = |next| chars.next_if(|&(_, c)| c == next).is_some();
        let mapped = match ch {
            '-' if follows('-') => {
                if follows('-') {
                    '—'
                } else {
                    '–'
                }
            }
            '\'' => {
                if follows('\'') {
                    '”'
                } else {
                    '’'
                }
            }
            '"' => '”',
            '\u{60}' => {
                if follows('\u{60}') {
                    '“'
                } else {
                    '‘'
                }
            }
            '!' if follows('\u{60}') => '¡',
            '?' if follows('\u{60}') => '¿',
            ',' if follows(',') => '„',
            '<' if follows('<') => '«',
            '>' if follows('>') => '»',
            _ => ch,
        };
        buffer.add(mapped, offset as u32);
    }
}
