//! PDF embedding with small, generated fonts. The tests need no TeX installation.

#![cfg(feature = "opentype")]

#[path = "../../tex-opentype/tests/support/font.rs"]
mod font;

use std::sync::Arc;

use tex_engine::pdf::native::NativeFontUse;
use tex_engine::pdf::writer::PdfWriter;
use tex_engine::state::NativeFont;
use tex_opentype::{Face, Instance, Options};

fn native(data: Arc<[u8]>) -> Arc<NativeFont> {
    let face = Face::new(data, 0).unwrap();
    Arc::new(NativeFont {
        path: "triangle".into(),
        instance: Instance::new(face, 655360, Options::default()),
    })
}

fn permissions(mut data: Vec<u8>, flags: u16) -> Arc<[u8]> {
    let entry = data[12..]
        .as_chunks::<16>()
        .0
        .iter()
        .find(|r| &r[..4] == b"OS/2")
        .unwrap();
    let offset = u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize;
    data[offset + 8..offset + 10].copy_from_slice(&flags.to_be_bytes());
    data.into()
}

/// Reduce the same glyphs in the same order for both types of outlines.
fn embed(data: Arc<[u8]>) -> Vec<u8> {
    let mut font = NativeFontUse::new(native(data)).unwrap();
    let mut writer = PdfWriter::new(0, false, (1, 5), Default::default());
    let object = writer.reserve();
    assert_eq!(font.encode(3, ""), 1);
    assert_eq!(font.encode(3, "ffi"), 1);
    assert_eq!(font.encode(2, "A"), 2);
    assert_eq!(font.encode(9, "𐀀"), 3);
    font.write(&mut writer, object).unwrap();
    let contents = writer.add_stream("", b"BT /N 10 Tf 20 30 Td <000100020003> Tj ET".to_vec());
    let pages = writer.reserve();
    let page = writer.add(format!(
        "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 100 60] \
        /Contents {contents} 0 R /Resources << /Font << /N {object} 0 R >> >> >>"
    ));
    writer.set(
        pages,
        format!("<< /Type /Pages /Count 1 /Kids [{page} 0 R] >>"),
    );
    let root = writer.add(format!("<< /Type /Catalog /Pages {pages} 0 R >>"));
    writer.finish(&format!("/Root {root} 0 R"))
}

fn font_stream(data: &[u8]) -> Vec<u8> {
    let file = lopdf::Document::load_mem(data).unwrap();
    let descriptor = file
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .find(|dict| dict.get(b"Type").and_then(|o| o.as_name()).ok() == Some(b"FontDescriptor"))
        .unwrap();
    let file_id = descriptor
        .get(b"FontFile2")
        .or_else(|_| descriptor.get(b"FontFile3"))
        .unwrap()
        .as_reference()
        .unwrap();
    file.get_object(file_id)
        .unwrap()
        .as_stream()
        .unwrap()
        .content
        .clone()
}

#[test]
fn truetype_cids_widths_and_clusters_follow_the_subset_order() {
    let pdf = embed(font::font_data());
    assert_eq!(pdf, embed(font::font_data()));
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Subtype /CIDFontType2"));
    assert!(text.contains("/CIDToGIDMap /Identity"));
    assert!(text.contains("/W [0 [600 300 700 600]]"));
    assert!(text.contains("<0001> <006600660069>"));
    assert!(text.contains("<0002> <0041>"));
    assert!(text.contains("<0003> <D800DC00>"));
    let program = font_stream(&pdf);
    let face = ttf_parser::Face::parse(&program, 0).unwrap();
    assert_eq!(face.number_of_glyphs(), 4);
    assert_eq!(face.glyph_hor_advance(ttf_parser::GlyphId(1)), Some(300));
    assert_eq!(face.glyph_hor_advance(ttf_parser::GlyphId(2)), Some(700));
}

#[test]
fn embedding_permissions_apply_before_any_text_is_written() {
    for flags in [0x0002, 0x0200] {
        let data = permissions(font::font_data().to_vec(), flags);
        assert!(NativeFontUse::new(native(data)).is_err());
    }
    let data = permissions(font::font_data().to_vec(), 0x0100);
    let mut usage = NativeFontUse::new(native(data.clone())).unwrap();
    assert_eq!(usage.encode(9, "𐀀"), 9);
    let mut writer = PdfWriter::new(0, false, (1, 5), Default::default());
    let slot = writer.reserve();
    usage.write(&mut writer, slot).unwrap();
    let output = writer.finish("");
    assert!(String::from_utf8_lossy(&output).contains("/W [0 [600] 9 [600]]"));
    assert_eq!(font_stream(&output), data.as_ref());
}

#[test]
fn an_invalid_glyph_cannot_leave_an_incomplete_font_dictionary() {
    let mut usage = NativeFontUse::new(native(font::font_data())).unwrap();
    usage.encode(100, "bad");
    let mut writer = PdfWriter::default();
    let slot = writer.reserve();
    assert!(usage.write(&mut writer, slot).is_err());
    assert!(!writer.is_set(slot));
    assert_eq!(writer.reserve(), slot + 1);
}

/// A name-keyed CFF with ten tiny Type 2 programs. Only glyphs 0, 2, 3
/// and 9 will be retained, in the order requested by the content stream.
fn cff_font() -> Arc<[u8]> {
    let mut cff = vec![1, 0, 4, 4];
    let name = b"Triangle-Regular";
    cff.extend([0, 1, 1, 1, 1 + name.len() as u8]);
    cff.extend(name);
    // Top DICT containing CharStrings and Private, followed by an empty
    // String INDEX and Global Subr INDEX.
    let chars_offset = cff.len() + 5 + 17 + 4;
    let mut chars = vec![0, 10, 1, 1];
    let mut codes = Vec::new();
    for _ in 0..10 {
        // Start at the origin, draw two edges of a triangle and close.
        codes.extend([139, 139, 21, 239, 139, 39, 239, 5, 14]);
        chars.push(1 + codes.len() as u8);
    }
    chars.extend(codes);
    cff.extend([0, 1, 1, 1, 18, 29]);
    cff.extend((chars_offset as u32).to_be_bytes());
    cff.extend([17, 29, 0, 0, 0, 2, 29]);
    cff.extend(((chars_offset + chars.len()) as u32).to_be_bytes());
    cff.extend([18, 0, 0, 0, 0]);
    assert_eq!(cff.len(), chars_offset);
    cff.extend(chars);
    cff.extend([139, 20]); // defaultWidthX = 0

    let source = font::font_data();
    let raw = ttf_parser::RawFace::parse(&source, 0).unwrap();
    let mut tables = vec![(b"CFF ", cff.as_slice())];
    for tag in [
        b"OS/2", b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"post",
    ] {
        tables.push((tag, raw.table(ttf_parser::Tag::from_bytes(tag)).unwrap()));
    }
    let mut sfnt = b"OTTO".to_vec();
    sfnt.extend(font::words(&[tables.len() as u16, 0, 0, 0]));
    let mut offset = 12 + 16 * tables.len() as u32;
    for (tag, table) in &tables {
        sfnt.extend(*tag);
        sfnt.extend([0; 4]);
        sfnt.extend(offset.to_be_bytes());
        sfnt.extend((table.len() as u32).to_be_bytes());
        offset += table.len() as u32;
    }
    for (_, table) in tables {
        sfnt.extend(table);
    }
    sfnt.into()
}

#[test]
fn cff_uses_a_cid_keyed_program_without_the_opentype_wrapper() {
    let source = cff_font();
    let pdf = embed(source.clone());
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Subtype /CIDFontType0 "));
    assert!(text.contains("/Subtype /CIDFontType0C"));
    assert!(!text.contains("CIDToGIDMap"));
    let program = font_stream(&pdf);
    assert_eq!(program[0], 1); // CFF major version
    let cff = ttf_parser::cff::Table::parse(&program).unwrap();
    assert_eq!(cff.number_of_glyphs(), 4);
    assert_eq!(cff.glyph_cid(ttf_parser::GlyphId(1)), Some(1));
    let data = permissions(source.to_vec(), 0x0100);
    assert!(NativeFontUse::new(native(data)).is_err());
}
