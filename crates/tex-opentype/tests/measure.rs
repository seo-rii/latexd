use std::sync::Arc;

use tex_opentype::{Direction, Face, FontRequest, GlyphMetrics, Instance, Options, Shaped};

#[path = "support/font.rs"]
mod font;
use font::{font_data, words};

fn instance(request: &str) -> Instance {
    Instance::new(
        Face::new(font_data(), 0).unwrap(),
        655360,
        FontRequest::parse(request).unwrap().options,
    )
}

#[test]
fn faces_are_shared_and_validated_before_use() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Instance>();
    let data = font_data();
    assert!(Face::new(Arc::from(&data[..12]), 0).is_none());
    assert!(Face::new(data.clone(), 1).is_none());
    let mut bad_metrics = data.to_vec();
    let record = bad_metrics[12..]
        .as_chunks_mut::<16>()
        .0
        .iter_mut()
        .find(|entry| &entry[..4] == b"hmtx")
        .unwrap();
    record[8..12].copy_from_slice(&(data.len() as u32 - 1).to_be_bytes());
    assert!(Face::new(Arc::from(bad_metrics), 0).is_none());
    let face = Face::new(data.clone(), 0).unwrap();
    assert_eq!(face.glyph_count(), 10);
    let fonts = [655360, 1310720].map(|size| Instance::new(face.clone(), size, Options::default()));
    assert_eq!(fonts[0].face().data().as_ptr(), data.as_ptr());
    assert_eq!(fonts[1].glyph(2).width, 2 * fonts[0].glyph(2).width);
    assert_eq!(fonts[0].glyph_of('𐀀'), 9);
    assert_eq!(fonts[0].glyph_of('Z'), 0);
    assert_eq!(fonts[0].glyph(u16::MAX), GlyphMetrics::default());
    assert_eq!(fonts[0].character('Z').width, fonts[0].glyph(0).width);
}

#[test]
fn ink_bounds_and_character_dimensions_are_distinct() {
    let font = instance("Example");
    assert_eq!(
        font.metrics().dimensions,
        [0, 218235, 109117, 72745, 288358, 655360, 72745, 458752]
    );
    assert_eq!(
        (font.metrics().ascent, font.metrics().descent),
        (524288, 131071)
    );
    let f = font.glyph(3);
    assert_eq!(
        (f.width, f.right, f.italic_correction),
        (196608, -33422, 33422)
    );
    assert_eq!(font.glyph(2).height, 472515);
    assert_eq!(font.character('A').height, 458752);
    assert_eq!(font.character('x').height, 288358);
    assert_eq!(font.glyph(1).right, 218235);
}

#[test]
fn a_symbol_font_does_not_reinterpret_unicode_as_legacy_codes() {
    let face = Face::new(font::encoded_font_data(3, 0), 0).unwrap();
    assert_eq!(face.character_range(), None);
    let font = Instance::new(face, 655360, Options::default());
    let shaped = font.shape("Af", Direction::Auto);
    assert_eq!(shaped.width, 2 * font.glyph(0).width);
    assert!(shaped.glyphs.iter().all(|glyph| glyph.id == 0));
}

#[test]
fn runs_round_the_accumulated_advance_once() {
    let font = instance("Example");
    assert_eq!(font.shape("", Direction::Auto), Shaped::default());
    let run = font.shape("fffff", Direction::Auto);
    assert_eq!(run.width, 983040);
    let run = font.shape("     ", Direction::Auto);
    assert_eq!(run.width, 1091174);
    assert_eq!(run.glyphs[4].x, 872940);
    assert_ne!(run.width, font.glyph(1).width * 5);
}

#[test]
fn horizontal_header_is_used_even_with_zero_descent_until_os2_opts_in() {
    let mut data = font_data().to_vec();
    let offset = |tag: &[u8]| {
        let entry = data[12..]
            .as_chunks::<16>()
            .0
            .iter()
            .find(|r| &r[..4] == tag)
            .unwrap();
        u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize
    };
    let (hhea, os2) = (offset(b"hhea"), offset(b"OS/2"));
    data[hhea + 6..hhea + 8].fill(0);
    data[os2..os2 + 2].copy_from_slice(&4u16.to_be_bytes());
    data[os2 + 68..os2 + 72].copy_from_slice(&words(&[700, -300i16 as u16]));
    let metrics = |bytes: &[u8]| {
        let face = Face::new(Arc::from(bytes), 0).unwrap();
        let m = Instance::new(face, 655360, Options::default()).metrics();
        (m.ascent, m.descent)
    };
    assert_eq!(metrics(&data), (524288, 0));
    data[os2 + 63] = 128;
    assert_eq!(metrics(&data), (458752, 196607));
}

#[test]
fn shaping_keeps_original_byte_offsets_across_mapping_and_direction() {
    let font = instance("Example:mapping=tex-text");
    let inspect = |text, direction| {
        font.shape(text, direction)
            .glyphs
            .into_iter()
            .map(|g| (g.id, g.cluster))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        inspect("𐀀---x--", Direction::Auto),
        [(9, 0), (8, 4), (4, 7), (7, 8)]
    );
    assert_eq!(inspect("אב", Direction::Auto), [(6, 2), (5, 0)]);
    assert_eq!(inspect("אב", Direction::LeftToRight), [(5, 0), (6, 2)]);
    assert_eq!(inspect("Ax", Direction::RightToLeft), [(4, 1), (2, 0)]);
    assert_eq!(inspect("Ax", Direction::Auto), [(2, 0), (4, 1)]);
}

#[test]
fn spacing_and_width_transform_use_different_units() {
    let font = instance("Example:extend=1.2;letterspace=3;slant=.25;embolden=1");
    assert_eq!(font.metrics().dimensions[..2], [16384, 281542]);
    assert_eq!(font.embolden(), 6554);
    assert_eq!(font.letter_space(), 19660);
    assert_eq!(font.character('f').italic_correction, 40107 + 19660);
    let run = font.shape("AA", Direction::LeftToRight);
    assert_eq!(run.glyphs[1].x, 550502 + 19660);
    assert_eq!(run.width, 1101005 + 19660);
    let vertical = instance("Example:vertical");
    assert_eq!(vertical.shape("Af", Direction::Auto).width, 1310720);
    assert_eq!(vertical.character('f').width, 196608);
}
