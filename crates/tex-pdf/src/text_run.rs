//! Show operators for a text run, one font at a time.
//!
//! The font of a run may lack some of its characters. Those come from a core
//! font of the same style, from Symbol, or, as a last resort, from a box that
//! still carries the character for text extraction.

use std::collections::{BTreeMap, BTreeSet};

use tex_fonts::{ResolvedTexFont, encode_character};

use crate::{escape_pdf_bytes, pdf_visible_text, tex_font_show_operator};

/// The core fonts that can stand in for a face, in the order of F1 to F12.
const LATIN_FONTS: [&str; 12] = [
    "Times-Roman",
    "Times-Bold",
    "Times-Italic",
    "Times-BoldItalic",
    "Helvetica",
    "Helvetica-Bold",
    "Helvetica-Oblique",
    "Helvetica-BoldOblique",
    "Courier",
    "Courier-Bold",
    "Courier-Oblique",
    "Courier-BoldOblique",
];

/// A font that a page needs only for characters missing from its other fonts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FallbackFont {
    /// One of [`LATIN_FONTS`], in WinAnsiEncoding.
    Latin(usize),
    /// The box for characters that no font has.
    Missing,
}

impl FallbackFont {
    pub(crate) fn resource_name(self) -> String {
        match self {
            Self::Latin(index) => format!("L{}", index + 1),
            Self::Missing => "Missing".to_string(),
        }
    }

    pub(crate) fn build_object(self, object_id: usize) -> Vec<u8> {
        match self {
            Self::Latin(index) => format!(
                "{object_id} 0 obj << /Type /Font /Subtype /Type1 /BaseFont /{} /Encoding /WinAnsiEncoding >> endobj\n",
                LATIN_FONTS[index]
            ),
            Self::Missing => format!(
                "{object_id} 0 obj << /Type /Font /Subtype /Type3 /FontBBox [0 0 700 700] /FontMatrix [0.001 0 0 0.001 0 0] /Resources << >> /FirstChar 0 /LastChar 0 /Widths [700] /Encoding << /Type /Encoding /Differences [0 /missing] >> /CharProcs << /missing {} 0 R >> >> endobj\n",
                object_id + 1
            ),
        }
        .into_bytes()
    }

    /// The objects that follow the font object.
    pub(crate) fn build_related_objects(self, object_id: usize) -> Vec<Vec<u8>> {
        match self {
            Self::Latin(_) => Vec::new(),
            Self::Missing => {
                let glyph = "700 0 60 -20 640 680 d1 40 w 80 0 540 660 re S";
                vec![
                    format!(
                        "{} 0 obj << /Length {} >> stream\n{glyph}\nendstream\nendobj\n",
                        object_id + 1,
                        glyph.len()
                    )
                    .into_bytes(),
                ]
            }
        }
    }
}

/// How the font of a run maps characters to codes.
#[derive(Clone, Copy)]
pub(crate) enum RunEncoding {
    Tex(&'static ResolvedTexFont),
    /// A core font in its own encoding, of which only ASCII is used.
    Core,
    Symbol,
}

pub(crate) struct RunFont<'a> {
    pub(crate) resource: &'a str,
    pub(crate) encoding: RunEncoding,
    pub(crate) size_pt: f32,
    pub(crate) kerning: bool,
    /// The word and letter spacing that a space takes, for fonts without a
    /// space glyph.
    pub(crate) extra_space_em: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PieceFont {
    Run,
    Latin,
    Symbol,
    Missing,
}

/// Shows `text` at the current text position and collects the fallback fonts.
pub(crate) fn push_text_run(
    stream: &mut String,
    fallback_fonts: &mut BTreeSet<FallbackFont>,
    font: &RunFont,
    text: &str,
) {
    let visible_text = pdf_visible_text(text);
    // Every run sets its own position, so its trailing advance is not needed.
    if visible_text.trim().is_empty()
        && let RunEncoding::Tex(tex_font) = font.encoding
        && !tex_font.face.has_space_glyph()
    {
        return;
    }
    let mut pieces = Vec::<(PieceFont, String, Vec<u8>)>::new();
    for ch in visible_text.chars() {
        let (piece_font, code) = encode_with_fallback(font.encoding, ch);
        match pieces.last_mut() {
            Some((last_font, characters, codes)) if *last_font == piece_font => {
                characters.push(ch);
                codes.push(code);
            }
            _ => pieces.push((piece_font, ch.to_string(), vec![code])),
        }
    }
    if pieces.is_empty() {
        pieces.push((PieceFont::Run, String::new(), Vec::new()));
    }

    let latin_font = FallbackFont::Latin(latin_font_index(font.resource));
    let mut current_font = PieceFont::Run;
    let mut separator = "";
    for (piece_font, characters, codes) in pieces {
        stream.push_str(separator);
        separator = " ";
        if piece_font != current_font {
            let resource = match piece_font {
                PieceFont::Run => font.resource.to_string(),
                PieceFont::Latin => latin_font.resource_name(),
                PieceFont::Symbol => "F13".to_string(),
                PieceFont::Missing => FallbackFont::Missing.resource_name(),
            };
            stream.push_str(&format!("/{resource} {} Tf ", font.size_pt));
            current_font = piece_font;
        }
        let show = format!("({}) Tj", escape_pdf_bytes(&codes));
        match piece_font {
            PieceFont::Run => match font.encoding {
                RunEncoding::Tex(tex_font) => stream.push_str(&tex_font_show_operator(
                    tex_font,
                    &codes,
                    font.kerning,
                    font.extra_space_em,
                )),
                RunEncoding::Core | RunEncoding::Symbol => stream.push_str(&show),
            },
            PieceFont::Latin => {
                fallback_fonts.insert(latin_font);
                stream.push_str(&show);
            }
            PieceFont::Symbol => stream.push_str(&show),
            PieceFont::Missing => {
                fallback_fonts.insert(FallbackFont::Missing);
                let actual_text = characters
                    .encode_utf16()
                    .map(|unit| format!("{unit:04X}"))
                    .collect::<String>();
                stream.push_str(&format!(
                    "/Span << /ActualText <FEFF{actual_text}> >> BDC {show} EMC"
                ));
            }
        }
    }
}

fn encode_with_fallback(encoding: RunEncoding, ch: char) -> (PieceFont, u8) {
    if ch.is_control() && !ch.is_whitespace() {
        return (PieceFont::Missing, 0);
    }
    let run_code = match encoding {
        RunEncoding::Tex(font) => encode_character(font.face, ch),
        RunEncoding::Core if ch.is_whitespace() => Some(b' '),
        RunEncoding::Core => ch.is_ascii().then_some(ch as u8),
        RunEncoding::Symbol => symbol_code(ch),
    };
    if let Some(code) = run_code {
        (PieceFont::Run, code)
    } else if let Some(code) = win_ansi_code(ch) {
        (PieceFont::Latin, code)
    } else if let Some(code) = symbol_code(ch) {
        (PieceFont::Symbol, code)
    } else {
        (PieceFont::Missing, 0)
    }
}

/// The stand-in for the font of a resource, as an index into [`LATIN_FONTS`].
fn latin_font_index(resource: &str) -> usize {
    match resource {
        // Symbol, CMR7, Times and CMEX10.
        "F13" | "F16" | "F17" | "F21" => 0,
        "F18" => 1,
        // CMMI10, CMMI7 and Times italic.
        "F14" | "F15" | "F19" => 2,
        "F20" => 3,
        resource => resource
            .strip_prefix('F')
            .and_then(|slot| slot.parse::<usize>().ok())
            .filter(|slot| (1..=LATIN_FONTS.len()).contains(slot))
            .map_or(0, |slot| slot - 1),
    }
}

/// The code of a character in WinAnsiEncoding.
fn win_ansi_code(ch: char) -> Option<u8> {
    Some(match ch {
        ' '..='~' | '\u{a1}'..='\u{ff}' => ch as u8,
        '€' => 0x80,
        '‚' => 0x82,
        'ƒ' => 0x83,
        '„' => 0x84,
        '…' => 0x85,
        '†' => 0x86,
        '‡' => 0x87,
        'ˆ' => 0x88,
        '‰' => 0x89,
        'Š' => 0x8a,
        '‹' => 0x8b,
        'Œ' => 0x8c,
        'Ž' => 0x8e,
        '‘' => 0x91,
        '’' => 0x92,
        '“' => 0x93,
        '”' => 0x94,
        '•' => 0x95,
        '–' => 0x96,
        '—' => 0x97,
        '˜' => 0x98,
        '™' => 0x99,
        'š' => 0x9a,
        '›' => 0x9b,
        'œ' => 0x9c,
        'ž' => 0x9e,
        'Ÿ' => 0x9f,
        _ => return None,
    })
}

/// The built-in encoding of the Symbol font, apart from the characters that
/// have their ASCII code there. The first character of a code is the one that
/// text extraction returns.
const SYMBOL_CODES: [(char, u8); 65] = [
    ('∀', 0x22),
    ('∃', 0x24),
    ('∋', 0x27),
    ('∗', 0x2a),
    ('*', 0x2a),
    ('−', 0x2d),
    ('-', 0x2d),
    ('≅', 0x40),
    ('∴', 0x5c),
    ('⊥', 0x5e),
    ('∼', 0x7e),
    ('′', 0xa2),
    ('≤', 0xa3),
    ('∞', 0xa5),
    ('↔', 0xab),
    ('←', 0xac),
    ('↑', 0xad),
    ('→', 0xae),
    ('↓', 0xaf),
    ('°', 0xb0),
    ('±', 0xb1),
    ('″', 0xb2),
    ('≥', 0xb3),
    ('×', 0xb4),
    ('∝', 0xb5),
    ('∂', 0xb6),
    ('•', 0xb7),
    ('÷', 0xb8),
    ('≠', 0xb9),
    ('≡', 0xba),
    ('≈', 0xbb),
    ('ℵ', 0xc0),
    ('ℑ', 0xc1),
    ('ℜ', 0xc2),
    ('℘', 0xc3),
    ('⊗', 0xc4),
    ('⊕', 0xc5),
    ('∅', 0xc6),
    ('∩', 0xc7),
    ('∪', 0xc8),
    ('⊃', 0xc9),
    ('⊇', 0xca),
    ('⊄', 0xcb),
    ('⊂', 0xcc),
    ('⊆', 0xcd),
    ('∈', 0xce),
    ('∉', 0xcf),
    ('∠', 0xd0),
    ('∇', 0xd1),
    ('∏', 0xd5),
    ('√', 0xd6),
    ('⋅', 0xd7),
    ('¬', 0xd8),
    ('∧', 0xd9),
    ('∨', 0xda),
    ('⇔', 0xdb),
    ('⇐', 0xdc),
    ('⇑', 0xdd),
    ('⇒', 0xde),
    ('⇓', 0xdf),
    ('◊', 0xe0),
    ('⟨', 0xe1),
    ('∑', 0xe5),
    ('⟩', 0xf1),
    ('∫', 0xf2),
];

fn symbol_code(ch: char) -> Option<u8> {
    match ch {
        ch if ch.is_whitespace() => Some(b' '),
        '!'
        | '#'
        | '%'
        | '&'
        | '('
        | ')'
        | '+'
        | ','
        | '.'
        | '/'
        | '0'..='9'
        | ':'
        | ';'
        | '<'
        | '='
        | '>'
        | '?'
        | '['
        | ']'
        | '_'
        | '{'
        | '|'
        | '}' => Some(ch as u8),
        _ => SYMBOL_CODES
            .iter()
            .find_map(|(character, code)| (*character == ch).then_some(*code)),
    }
}

/// The `bfchar` block of the ToUnicode map of the Symbol font.
pub(crate) fn symbol_to_unicode_mappings() -> String {
    let mut mappings = BTreeMap::new();
    for (character, code) in SYMBOL_CODES {
        mappings.entry(code).or_insert(character);
    }
    for code in b' '..=b'~' {
        if symbol_code(code as char) == Some(code) {
            mappings.entry(code).or_insert(code as char);
        }
    }
    let entries = mappings
        .iter()
        .map(|(code, character)| format!("<{code:02X}> <{:04X}>\n", u32::from(*character)))
        .collect::<String>();
    format!("{} beginbfchar\n{entries}endbfchar", mappings.len())
}
