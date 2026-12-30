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
    /// Text after the optional punctuation mapping, for display and
    /// the Unicode text field of XDV glyph runs.
    pub fn mapped_text<'a>(&self, text: &'a str) -> std::borrow::Cow<'a, str> {
        let punctuation = self.options.mapping.as_deref() == Some("tex-text");
        if !punctuation && self.private.is_none() {
            return text.into();
        }
        let extract = |ch| self.private_glyph(ch).map_or(ch, |(_, value)| value);
        let mut mapped = String::new();
        if punctuation {
            tex_text(text, |ch, _| mapped.push(extract(ch)));
        } else {
            mapped.extend(text.chars().map(extract));
        }
        mapped.into()
    }

    /// Shapes one directional run. Split mixed-direction text into runs
    /// before calling this. Supply the text in logical order even for RTL.
    pub fn shape(&self, text: &str, direction: Direction) -> Shaped {
        if text.is_empty() {
            return Shaped::default();
        }
        let parsed = self.face.parsed();
        if !parsed
            .tables()
            .cmap
            .is_some_and(|cmap| cmap.subtables.into_iter().any(|table| table.is_unicode()))
        {
            return self.unencoded_run(&parsed, text, direction);
        }
        let face = hb::Face::from_face(parsed);
        let mut buffer = hb::UnicodeBuffer::new();
        let mapped = self.options.mapping.as_deref() == Some("tex-text");
        let selector = |ch| matches!(ch, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}');
        if mapped || (!text.is_ascii() && text.chars().any(selector)) {
            // A supported base consumes an unrecognized variation selector.
            // Keep real cmap 14 sequences together for the shaper, and keep
            // original offsets even when an unsupported selector disappears.
            let mut previous = None;
            let mut add = |ch, offset| {
                let base = previous.replace(ch);
                if selector(ch)
                    && let Some(base) = base
                    && face.glyph_index(base).is_some()
                    && face.glyph_variation_index(base, ch).is_none()
                {
                    return;
                }
                buffer.add(ch, offset);
            };
            if mapped {
                tex_text(text, add);
            } else {
                for (offset, ch) in text.char_indices() {
                    add(ch, offset as u32);
                }
            }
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
            // An explicit private slot selects an already chosen glyph.
            // Replace only missing cmap entries. Preserve the shaper's
            // cluster offsets and accumulate advances in font units.
            let mut id = info.glyph_id as u16;
            let mut advance = pos.x_advance;
            if id == 0
                && self.private.is_some()
                && let Some(ch) = text
                    .get(info.cluster as usize..)
                    .and_then(|s| s.chars().next())
                && let Some((index, _)) = self.private_glyph(ch)
            {
                id = index;
                advance = face
                    .glyph_hor_advance(hb::ttf_parser::GlyphId(id))
                    .unwrap_or_default()
                    .into();
            }
            let (advance, dx, dy) = if vertical {
                // XDV expresses even vertical runs along the local baseline.
                let advance = if pos.y_advance == 0 {
                    0
                } else {
                    face.glyph_ver_advance(hb::ttf_parser::GlyphId(id))
                        .map_or(i64::from(face.units_per_em()), i64::from)
                };
                (advance, 0, 0)
            } else {
                (
                    i64::from(advance),
                    i64::from(pos.x_offset),
                    i64::from(pos.y_offset),
                )
            };
            if advance != 0 && !glyphs.is_empty() {
                extra = extra.saturating_add(spacing);
            }
            glyphs.push(Glyph {
                id,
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

    /// The shaper can fall back to legacy character maps. XeTeX uses glyph
    /// zero throughout when the font has no Unicode map, as in a character query.
    fn unencoded_run(
        &self,
        face: &hb::ttf_parser::Face<'_>,
        text: &str,
        direction: Direction,
    ) -> Shaped {
        let missing = hb::ttf_parser::GlyphId(0);
        let advance = if self.options.vertical {
            face.glyph_ver_advance(missing)
                .unwrap_or(face.units_per_em())
        } else {
            face.glyph_hor_advance(missing).unwrap_or_default()
        };
        let mut glyphs = Vec::new();
        let mut add = |_, cluster| {
            glyphs.push(Glyph {
                id: 0,
                x: 0,
                y: 0,
                cluster,
            })
        };
        if self.options.mapping.as_deref() == Some("tex-text") {
            tex_text(text, add);
        } else {
            for (offset, c) in text.char_indices() {
                add(c, offset as u32);
            }
        }
        if direction == Direction::RightToLeft {
            glyphs.reverse();
        }
        let spacing = if advance == 0 { 0 } else { self.letter_space() };
        let (mut x, mut extra) = (0i64, 0i32);
        for (i, glyph) in glyphs.iter_mut().enumerate() {
            if i > 0 {
                extra = extra.saturating_add(spacing);
            }
            glyph.x = self.scale.x(x, 0).saturating_add(extra);
            x += i64::from(advance);
        }
        Shaped {
            width: self.scale.x(x, 0).saturating_add(extra),
            glyphs,
        }
    }
}

/// Apply the punctuation mapping while retaining the byte offset of the
/// first character of each substitution.
fn tex_text(text: &str, mut add: impl FnMut(char, u32)) {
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
        add(mapped, offset as u32);
    }
}
