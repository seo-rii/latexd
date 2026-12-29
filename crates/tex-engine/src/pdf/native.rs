//! Type 0 PDF fonts for shaped text. The content streams use two-byte
//! character identifiers assigned in the same order as the subset glyphs.
//! Positions and synthetic transforms belong to the page, widths to the face.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use subsetter::GlyphRemapper;
use ttf_parser::{Face, GlyphId, Tag};

use super::type1::subset_tag;
use super::writer::{PdfWriter, number};
use crate::state::NativeFont;

#[derive(Clone, Copy, PartialEq)]
enum Program {
    TrueType,
    Cff,
    WholeTrueType,
}

/// One font dictionary in a document, shared across its content streams.
pub struct NativeFontUse {
    font: Arc<NativeFont>,
    program: Program,
    mapper: GlyphRemapper,
    /// CID to original glyph number.
    glyphs: BTreeMap<u16, u16>,
    /// CID to text of the source cluster. A ligature may span several scalars.
    text: BTreeMap<u16, String>,
    /// Explicit glyph IDs with no input text, mapped to their CIDs.
    explicit: BTreeMap<u16, u16>,
}

impl NativeFontUse {
    /// Check outline format and embedding permissions before emitting text.
    pub fn new(font: Arc<NativeFont>) -> Result<Self, String> {
        let face = parse(&font)?;
        let program = program(&face, font.face().data())?;
        let mut mapper = GlyphRemapper::new();
        mapper.remap(0);
        Ok(Self {
            font,
            program,
            mapper,
            glyphs: BTreeMap::from([(0, 0)]),
            text: BTreeMap::new(),
            explicit: BTreeMap::new(),
        })
    }

    /// Register the glyph and return the two-byte code for a PDF text operator.
    /// Supply a cluster's text on its first glyph and an empty string on the rest.
    pub fn encode(&mut self, gid: u16, text: &str) -> u16 {
        let cid = if self.program == Program::WholeTrueType {
            gid
        } else {
            self.mapper.remap(gid)
        };
        self.glyphs.insert(cid, gid);
        if !text.is_empty() {
            self.text.entry(cid).or_insert_with(|| text.to_owned());
        }
        cid
    }

    /// XDV retains the full glyph number. A PDF subset can only include
    /// outlines present in the face, so fall back to .notdef for a bad ID.
    pub fn encode_explicit(&mut self, gid: u16) -> u16 {
        let gid = if gid < self.font.face().glyph_count() {
            gid
        } else {
            0
        };
        let cid = self.encode(gid, "");
        if gid != 0 {
            self.explicit.insert(gid, cid);
        }
        cid
    }

    /// Resolve all explicit glyphs in one cmap walk per font. Always prefer
    /// actual source clusters when the same glyph also occurs in text.
    fn unicode_map(&self, face: &Face<'_>) -> String {
        let Some(cmap) = face.tables().cmap.filter(|_| !self.explicit.is_empty()) else {
            return to_unicode(&self.text);
        };
        let mut text = self.text.clone();
        for table in cmap.subtables {
            if table.is_unicode() {
                table.codepoints(|code| {
                    if let Some(ch) = char::from_u32(code)
                        && let Some(id) = face.glyph_index(ch)
                        && let Some(&cid) = self.explicit.get(&id.0)
                    {
                        text.entry(cid).or_insert_with(|| ch.to_string());
                    }
                });
            }
        }
        to_unicode(&text)
    }

    /// Fill the reserved Type 0 dictionary and its descendant objects. Finish
    /// all fallible font operations before adding any objects to the writer.
    pub fn write(&self, writer: &mut PdfWriter, object: usize) -> Result<(), String> {
        let face = parse(&self.font)?;
        if self
            .glyphs
            .values()
            .any(|&gid| gid >= face.number_of_glyphs())
        {
            return Err("native font contains an out-of-range glyph reference".into());
        }
        let data = self.font.face().data();
        let bytes = match self.program {
            Program::WholeTrueType => data.to_vec(),
            _ => {
                let subset = subsetter::subset(data, self.font.face().index(), &self.mapper)
                    .map_err(|e| format!("could not subset native font: {e}"))?;
                if self.program == Program::Cff {
                    // A CIDFontType0C stream contains only the CFF table.
                    ttf_parser::RawFace::parse(&subset, 0)
                        .ok()
                        .and_then(|sfnt| sfnt.table(Tag::from_bytes(b"CFF ")))
                        .ok_or("native font subset has no CFF table")?
                        .to_vec()
                } else {
                    subset
                }
            }
        };
        let mut name = postscript_name(&face);
        if self.program != Program::WholeTrueType {
            let glyphs = self
                .glyphs
                .iter()
                .map(|(cid, gid)| format!("{cid}:{gid}"))
                .collect();
            name = format!("{}+{name}", subset_tag(&name, &glyphs));
        }
        let (subtype, file, stream, mapping) = if self.program == Program::Cff {
            (
                "CIDFontType0",
                "FontFile3",
                "/Subtype /CIDFontType0C".to_string(),
                "",
            )
        } else {
            (
                "CIDFontType2",
                "FontFile2",
                format!("/Length1 {}", bytes.len()),
                "/CIDToGIDMap /Identity",
            )
        };
        let program = writer.add_stream(stream, bytes);
        let descriptor = writer.add(descriptor(&face, &name, file, program));
        let widths = widths(&face, &self.glyphs);
        let descendant = writer.add(format!(
            "<< /Type /Font /Subtype /{subtype} /BaseFont /{name}\n\
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>\n\
             /FontDescriptor {descriptor} 0 R {mapping} /W [{widths}] >>"
        ));
        let cmap = writer.add_stream("", self.unicode_map(&face).into_bytes());
        writer.set(
            object,
            format!(
                "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H\n\
             /DescendantFonts [{descendant} 0 R] /ToUnicode {cmap} 0 R >>"
            ),
        );
        Ok(())
    }
}

fn parse(font: &NativeFont) -> Result<Face<'_>, String> {
    Face::parse(font.face().data(), font.face().index())
        .map_err(|e| format!("could not read native font: {e}"))
}

fn program(face: &Face<'_>, data: &[u8]) -> Result<Program, String> {
    let table = |name| face.raw_face().table(Tag::from_bytes(name));
    let flags = match table(b"OS/2") {
        Some(os2) => {
            let bytes = os2
                .get(8..10)
                .ok_or("truncated OS/2 embedding permissions")?;
            u16::from_be_bytes([bytes[0], bytes[1]])
        }
        None => 0,
    };
    if flags & 0x0002 != 0 {
        return Err("font embedding is restricted by the font's OS/2 table".into());
    }
    if flags & 0x0200 != 0 {
        return Err("the font permits bitmap embedding only".into());
    }
    let truetype = table(b"glyf").is_some() && table(b"loca").is_some();
    if flags & 0x0100 != 0 {
        if truetype && !data.starts_with(b"ttcf") && table(b"fvar").is_none() {
            return Ok(Program::WholeTrueType);
        }
        return Err("the font forbids subsetting and cannot be embedded whole".into());
    }
    if truetype {
        Ok(Program::TrueType)
    } else if table(b"CFF ").is_some() {
        Ok(Program::Cff)
    } else {
        Err("unsupported native font outlines for PDF embedding".into())
    }
}

fn postscript_name(face: &Face<'_>) -> String {
    let name = face
        .names()
        .into_iter()
        .filter(|record| record.name_id == ttf_parser::name_id::POST_SCRIPT_NAME)
        .find_map(|record| record.to_string());
    let safe: String = name
        .as_deref()
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_graphic() && !"()<>[]{}/%#".contains(*c))
        .take(100)
        .collect();
    if safe.is_empty() {
        "NativeFont".to_owned()
    } else {
        safe
    }
}

fn descriptor(face: &Face<'_>, name: &str, file: &str, program: usize) -> String {
    let scale = |n: i16| (f64::from(n) * 1000.0 / f64::from(face.units_per_em())).round() as i32;
    let bbox = face.global_bounding_box();
    let bbox = [bbox.x_min, bbox.y_min, bbox.x_max, bbox.y_max].map(scale);
    let [left, bottom, right, top] = bbox;
    let ascent = scale(face.ascender());
    let descent = scale(face.descender());
    let cap = face.capital_height().map_or(ascent, scale);
    let angle = number(f64::from(face.italic_angle()), 3);
    let flags = 4 | i32::from(face.is_monospaced()) | (i32::from(face.is_italic()) << 6);
    let stem = if face.is_bold() { 120 } else { 80 };
    format!(
        "<< /Type /FontDescriptor /FontName /{name} /Flags {flags}\n\
         /FontBBox [{left} {bottom} {right} {top}] /ItalicAngle {angle}\n\
         /Ascent {ascent} /Descent {descent} /CapHeight {cap} /StemV {stem}\n\
         /{file} {program} 0 R >>"
    )
}

/// CID widths use 1000 units per em. A full font may have holes between
/// codes, so start a fresh array at each gap.
fn widths(face: &Face<'_>, glyphs: &BTreeMap<u16, u16>) -> String {
    let mut out = String::new();
    let mut next = None;
    for (&cid, &gid) in glyphs {
        if next != Some(cid) {
            if !out.is_empty() {
                out.push_str("] ");
            }
            let _ = write!(out, "{cid} [");
        } else {
            out.push(' ');
        }
        let advance = face.glyph_hor_advance(GlyphId(gid)).unwrap_or_default();
        out.push_str(&number(
            f64::from(advance) * 1000.0 / f64::from(face.units_per_em()),
            4,
        ));
        next = cid.checked_add(1);
    }
    out.push(']');
    out
}

fn to_unicode(text: &BTreeMap<u16, String>) -> String {
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    let mut entries = text.iter();
    while entries.len() != 0 {
        let _ = writeln!(out, "{} beginbfchar", entries.len().min(100));
        for (cid, cluster) in entries.by_ref().take(100) {
            let _ = write!(out, "<{cid:04X}> <");
            for unit in cluster.encode_utf16() {
                let _ = write!(out, "{unit:04X}");
            }
            out.push_str(">\n");
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out
}
