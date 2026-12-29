use tex_opentype::{
    Face, FontRequest, Instance, MathAxis::*, MathCorner::*, MathPart, MathVariant, Options,
};

#[path = "support/font.rs"]
mod font;
use font::{build_font, words};

fn math_table() -> Vec<u8> {
    let mut constants = words(&[70, 50, 1300, 40000]);
    for index in 14..=64 {
        let value = match index {
            15 => 250,
            64 => -556i16 as u16,
            _ => index,
        };
        constants.extend(words(&[value, 0]));
    }
    constants.extend(words(&[60]));

    let mut info = words(&[8, 22, 36, 42]);
    info.extend(words(&[8, 1, 125, 0, 1, 1, 3])); // italic correction for f
    info.extend(words(&[8, 1, 0, 0, 1, 1, 3])); // accent exactly at its origin
    info.extend(words(&[1, 1, 4])); // extended shape
    info.extend(words(&[12, 1, 18, 40, 46, 52, 1, 1, 3]));
    // Two correction heights at the top right and flat kerns elsewhere.
    info.extend(words(&[
        2,
        -100i16 as u16,
        0,
        250,
        0,
        -50i16 as u16,
        0,
        0,
        0,
        80,
        0,
    ]));
    for kern in [10, 20, 30] {
        info.extend(words(&[0, kern, 0]));
    }

    // Glyph 4 grows in both directions. Only its vertical form has an assembly.
    let mut variants = words(&[50, 14, 20, 1, 1, 26, 74, 1, 1, 4, 1, 1, 4]);
    variants.extend(words(&[12, 2, 4, 680, 7, 1000]));
    variants.extend(words(&[33, 0, 3]));
    variants.extend(words(&[5, 0, 100, 300, 0]));
    variants.extend(words(&[6, 120, 130, 250, 1]));
    variants.extend(words(&[9, 100, 0, 310, 0]));
    variants.extend(words(&[0, 1, 8, 1024]));

    let start = 10 + constants.len() as u16;
    let mut table = words(&[1, 0, 10, start, start + info.len() as u16]);
    table.extend(constants);
    table.extend(info);
    table.extend(variants);
    table
}

fn face() -> Face {
    Face::new(build_font(3, 10, Some(math_table())), 0).unwrap()
}

#[test]
fn percentages_and_parameter_count_stay_unscaled() {
    let face = face();
    let raw = face.math().unwrap().constants().unwrap();
    assert_eq!(raw.axis_height, 250);
    assert_eq!(raw.display_operator_min_height, 40000);
    assert_eq!(raw.radical_kern_after_degree, -556);
    for (index, value) in raw.dimensions().iter().enumerate() {
        let number = 9 + index as i32;
        if (14..=63).contains(&number) && number != 15 {
            assert_eq!(*value, number);
        }
    }
    let options = FontRequest::parse("Triangle:extend=2").unwrap().options;
    let font = Instance::new(face, 655360, options);
    let c = font.math().unwrap().constants().unwrap();
    let params = c.dimensions();
    assert_eq!(params[..5], [65, 70, 50, 851968, 26214400]);
    assert_eq!(c.axis_height, 163840);
    assert_eq!(params[55..], [-364379, 60]);
}

#[test]
fn glyph_info_preserves_explicit_zero_and_kern_range_boundaries() {
    let face = face();
    let raw = face.math().unwrap();
    assert_eq!(raw.italic_correction(3), Some(125));
    assert_eq!(raw.top_accent(3), Some(0));
    assert_eq!(raw.top_accent(2), None);
    assert!(raw.is_extended_shape(4));
    assert!(!raw.is_extended_shape(3));
    assert_eq!(raw.kern(3, TopRight, -101), Some(-50));
    assert_eq!(raw.kern(3, TopRight, -100), Some(0));
    assert_eq!(raw.kern(3, TopRight, 249), Some(0));
    assert_eq!(raw.kern(3, TopRight, 250), Some(80));
    assert_eq!(raw.kern(3, TopLeft, 0), Some(10));
    assert_eq!(raw.kern(3, BottomRight, i32::MAX), Some(20));
    assert_eq!(raw.kern(3, BottomLeft, i32::MIN), Some(30));
    assert_eq!(raw.kern(4, BottomLeft, 0), None);
    let font = Instance::new(face, 655360, Options::default());
    let math = font.math().unwrap();
    assert_eq!(math.italic_correction(3), Some(81920));
    assert_eq!(math.kern(3, TopRight, 163839), Some(0));
    assert_eq!(math.kern(3, TopRight, 163840), Some(52429));
}

#[test]
fn constructions_distinguish_axes_and_preserve_part_order() {
    let font = Instance::new(face(), 2000, Options::default());
    let math = font.math().unwrap();
    assert_eq!(
        math.variants(4, Horizontal),
        [MathVariant {
            id: 8,
            advance: 2048
        }]
    );
    assert_eq!(
        math.variants(4, Vertical),
        [
            MathVariant {
                id: 4,
                advance: 1360
            },
            MathVariant {
                id: 7,
                advance: 2000
            },
        ]
    );
    assert!(math.assembly(4, Horizontal).is_none());
    let assembly = math.assembly(4, Vertical).unwrap();
    assert_eq!(math.min_connector_overlap(), Some(100));
    assert_eq!(assembly.italic_correction, 66);
    assert_eq!(
        assembly.parts.iter().map(|p| p.id).collect::<Vec<_>>(),
        [5, 6, 9]
    );
    assert!(!assembly.parts[0].extender);
    assert_eq!(
        assembly.parts[1],
        MathPart {
            id: 6,
            start_connector: 240,
            end_connector: 260,
            full_advance: 500,
            extender: true,
        }
    );
}

#[test]
fn missing_and_invalid_tables_leave_text_measurement_available() {
    let text = Face::new(font::font_data(), 0).unwrap();
    assert!(text.math().is_none());
    let invalid = Face::new(build_font(3, 10, Some(vec![0; 8])), 0).unwrap();
    assert!(invalid.math().is_none());
    let mut short = math_table();
    short.truncate(223); // only one byte left for the final percentage
    let short = Face::new(build_font(3, 10, Some(short)), 0).unwrap();
    assert!(short.math().is_none());
    let mut broken = math_table();
    broken[4..6].copy_from_slice(&1u16.to_be_bytes());
    let partial = Face::new(build_font(3, 10, Some(broken)), 0).unwrap();
    let partial = partial.math().unwrap();
    assert!(partial.constants().is_none());
    assert_eq!(partial.italic_correction(3), Some(125));
    let mut table = math_table();
    // The last assembly part and the horizontal variant point past maxp.
    let end = table.len();
    table[end - 18..end - 16].copy_from_slice(&10u16.to_be_bytes());
    table[end - 4..end - 2].copy_from_slice(&10u16.to_be_bytes());
    let face = Face::new(build_font(3, 10, Some(table)), 0).unwrap();
    let math = face.math().unwrap();
    assert!(math.assembly(4, Vertical).is_none());
    assert!(math.variants(4, Horizontal).is_empty());
    assert!(math.variants(u16::MAX, Vertical).is_empty());
    assert!(math.italic_correction(u16::MAX).is_none());
}
