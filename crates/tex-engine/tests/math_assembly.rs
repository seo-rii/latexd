//! MATH constructions. The triangle font has deliberately different
//! ink bounds, part advances, connector lengths and horizontal widths.

#![cfg(feature = "opentype")]

#[allow(dead_code)]
#[path = "../../tex-opentype/tests/support/font.rs"]
mod font;

use std::sync::Arc;

use font::{build_font, words};
use tex_engine::pdf::page::PageOp;
use tex_engine::texmf::{NativeHost, Texmf};
use tex_engine::{Config, Engine, Program};
use tex_opentype::MathAxis;

fn construction(extender: u16, end_connector: u16, middle: bool) -> Arc<[u8]> {
    assembly_font(MathAxis::Vertical, extender, end_connector, middle)
}

fn assembly_font(axis: MathAxis, extender: u16, end_connector: u16, middle: bool) -> Arc<[u8]> {
    let mut table = words(&[1, 0, 10, 0, 224, 70, 50, 1300, 2000]);
    for index in 14..=64 {
        let value = match index {
            59 | 60 => 50, // radical clearances
            61 => 40,      // rule thickness
            _ => 0,
        };
        table.extend(words(&[value, 0]));
    }
    table.extend(words(&[60]));
    // A single construction for glyph 4 with two pre-drawn sizes.
    table.extend(words(&match axis {
        MathAxis::Vertical => [50, 12, 0, 1, 0],
        MathAxis::Horizontal => [50, 0, 12, 0, 1],
    }));
    table.extend(words(&[18, 1, 1, 4, 12, 2, 4, 680, 7, 1000]));
    table.extend(words(&[33, 0, if middle { 5 } else { 3 }]));
    table.extend(words(&[2, 0, 100, 1000, 0]));
    table.extend(words(&[3, 120, end_connector, extender, 1]));
    if middle {
        table.extend(words(&[5, 100, 100, 1000, 0]));
        table.extend(words(&[4, 130, 120, extender, 1]));
    }
    table.extend(words(&[9, 100, 0, 1000, 0]));
    build_font(3, 10, Some(table))
}

/// The x has italic correction plus right kerns. The A has left kerns.
/// The f has none. Each corner switches between two values at one height.
fn script_font() -> Arc<[u8]> {
    let mut table = words(&[1, 0, 10, 224, 0, 70, 50, 1300, 2000]);
    for index in 14..=64 {
        let value = match index {
            18 => 220,
            19 => 350,
            21 | 26 => 340,
            22 => 300,
            23 => 100,
            25 => 150,
            _ => 0,
        };
        table.extend(words(&[value, 0]));
    }
    table.extend(words(&[60, 8, 0, 0, 22]));
    table.extend(words(&[8, 1, 105, 0, 1, 1, 4])); // italic correction
    table.extend(words(&[20, 2, 0, 28, 0, 42, 56, 0, 70, 0, 1, 2, 2, 4]));
    for (height, low, high) in [
        (500, 90, 30),   // A, top left
        (100, 15, 90),   // A, bottom left
        (450, -120, 50), // x, top right
        (200, -75, 35),  // x, bottom right
    ] {
        table.extend(words(&[1, height, 0, low as u16, 0, high, 0]));
    }
    build_font(3, 10, Some(table))
}

fn run(font: Arc<[u8]>, cases: &str, xdv: bool) -> Box<Engine> {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    std::fs::write(root.join("test.ttf"), font).unwrap();
    let preamble = r#"\catcode123=1 \catcode125=2 \catcode35=6 \catcode36=3
\font\M="[test.ttf]:script=math" at 10pt
\def\set#1{\textfont#1=\M \scriptfont#1=\M \scriptscriptfont#1=\M }
\set0\set2\set3
\delimiterfactor=1000 \delimitershortfall=0pt
\immediate\openout1=sizes.dat
\def\bar#1{\hbox{\vrule width2pt height#1pt depth3pt}}
\def\test#1{\setbox0=\hbox{$#1$}\immediate\write1{\number\wd0,\number\ht0,\number\dp0}\shipout\box0}
\def\pair#1{\test{\left\Udelimiter4 0 120 \bar{#1}\right\Udelimiter5 0 120 }}
"#;
    std::fs::write(root.join("test.tex"), format!("{preamble}{cases}\n\\end\n")).unwrap();
    let config = Config {
        program: Program::XeTex,
        ini: true,
        xdv,
        ..Config::default()
    };
    let host = NativeHost::new(root, Arc::new(Texmf::default()));
    let mut engine = Engine::initex(config, Some(Box::new(host)));
    engine.run("test.tex");
    assert_eq!(
        engine.history,
        0,
        "{}",
        String::from_utf8_lossy(&engine.log_file)
    );
    engine
}

fn glyphs(engine: &Engine) -> impl Iterator<Item = (u16, i32)> + '_ {
    // A single XDV glyph with zero offsets, and its pen advance.
    engine
        .ship
        .dvi
        .windows(17)
        .filter(|item| item[0] == 253 && item[5..15] == [0, 1, 0, 0, 0, 0, 0, 0, 0, 0])
        .map(|item| {
            (
                u16::from_be_bytes([item[15], item[16]]),
                i32::from_be_bytes(item[1..5].try_into().unwrap()),
            )
        })
}

fn ids(engine: &Engine) -> Vec<u16> {
    glyphs(engine)
        .map(|(id, advance)| {
            assert_eq!(advance, 0);
            id
        })
        .collect()
}

const SCRIPTS: &str = r#"\catcode94=7 \catcode95=8
\font\S="[test.ttf]:script=math" at 7pt
\scriptfont0=\S \scriptfont2=\S \scriptfont3=\S
\def\x{\Umathchar 0 0 120 }\def\A{\Umathchar 0 0 65 }\def\f{\Umathchar 0 0 102 }
\test{\x^\A}\test{\x_\A}\test{\x^\A_\A}
\test{\x^\f}\test{\x_\f}\test{\x^\f_\f}
\test{\f^\A}\test{\x^{\f\A}}\test{\x^{\hbox{\vrule width4pt height6pt}}}"#;

#[test]
fn facing_corners_use_the_larger_sum_at_the_two_ink_edges() {
    let engine = run(script_font(), SCRIPTS, true);
    // XeTeX 0.999995. For the lone subscript A the sums are -75 + 63
    // and 35 + 21. The second wins. With both scripts, the subscript
    // moves down across a correction height, making the first sum win.
    assert_eq!(
        &*engine.outputs["sizes.dat"],
        b"791675,553582,0\n\
        685506,294912,144179\n\
        717619,553582,206242\n\
        566887,543948,0\n\
        488244,294912,144179\n\
        534119,543948,196608\n\
        559022,553582,0\n\
        888013,553582,0\n\
        658637,616038,0\n"
    );
}

#[test]
fn paired_scripts_keep_the_superscript_at_the_italic_correction() {
    let engine = run(script_font(), SCRIPTS, false);
    for (page, subscript) in [(2, 319817), (5, 278529)] {
        let glyphs: Vec<_> = engine
            .pdf
            .pages
            .get(page)
            .unwrap()
            .ops
            .iter()
            .filter_map(|op| match op {
                PageOp::Native(g) => Some(g.h),
                _ => None,
            })
            .collect();
        let [base, sup, sub] = glyphs[..] else {
            panic!("expected three math glyphs")
        };
        assert_eq!(sup - base, 396493); // width 5 pt plus italic correction 1.05 pt
        assert_eq!(sub - base, subscript);
    }
}

const CASES: &str = r"\pair{5}\pair{6}\pair{6.5}\pair{10.7}\pair{19}
\test{\Uradical0 120 {\bar{30}}}";

#[test]
fn vertical_variants_grow_into_assemblies_with_bounded_overlap() {
    let engine = run(construction(1000, 130, false), CASES, true);
    // XeTeX 0.999995. The first request fits the last full glyph. The
    // next two need no repeat and exercise maximum and partial overlap.
    assert_eq!(
        &*engine.outputs["sizes.dat"],
        b"917504,327680,216269\n\
        917504,419758,419759\n\
        917504,425984,425984\n\
        917504,701235,649135\n\
        917504,1245184,862127\n\
        524288,2051276,196608\n"
    );
    assert_eq!(
        ids(&engine),
        [
            7, 7, // pre-drawn pair
            9, 2, 9, 2, // maximum overlap
            9, 2, 9, 2, // partial overlap
            9, 3, 2, 9, 3, 2, // one extender
            9, 3, 3, 2, 9, 3, 3, 2, // two extenders
            9, 3, 3, 2, // radical
        ]
    );
}

#[test]
fn parts_stack_vertically_in_the_page_and_in_the_preview() {
    let mut engine = run(construction(1000, 130, false), CASES, false);
    let page = engine.pdf.pages.get(2).unwrap();
    let pieces: Vec<_> = page
        .ops
        .iter()
        .filter_map(|op| match op {
            PageOp::Native(placed) => {
                assert!(placed.word.origins[0] > 0);
                Some((placed.h, placed.v, placed.word.glyphs[0].id))
            }
            _ => None,
        })
        .collect();
    assert_eq!(pieces.len(), 4);
    for pair in pieces.chunks_exact(2) {
        assert_eq!((pair[0].2, pair[1].2), (9, 2));
        assert_eq!(pair[0].0, pair[1].0);
        assert_eq!(pair[1].1 - pair[0].1, 419430);
    }
    assert_eq!(pieces[2].0 - pieces[0].0, 8 * 65536);
    let files = engine.single_page_files(&[2, 5], "test.pdf");
    for bytes in files {
        let doc = lopdf::Document::load_mem(&bytes).unwrap();
        let pages = doc.get_pages();
        assert_eq!(pages.len(), 1);
        let stream = doc.get_page_content(pages[&1]);
        assert_eq!(String::from_utf8_lossy(&stream).matches(" Tj").count(), 4);
    }
}

#[test]
fn brace_extenders_repeat_equally_and_one_sided_connectors_need_no_overlap() {
    let brace = run(construction(1000, 130, true), r"\pair{25}", true);
    let side = [9, 4, 4, 5, 3, 3, 2];
    assert_eq!(ids(&brace), side.repeat(2));
    // Only the bottom joint overlaps. Three extenders already reach
    // 49.5 pt, even though four would be needed with two-sided connectors.
    let bar = run(construction(1000, 0, false), r"\pair{24.625}", true);
    assert_eq!(ids(&bar), [9, 3, 3, 3, 2].repeat(2));
}

#[test]
fn non_growing_and_oversized_recipes_fall_back() {
    // A degenerate extender makes no progress. A tiny one exceeds the
    // part count bound. Both retain the largest complete variant.
    for advance in [50, 51] {
        let engine = run(construction(advance, 130, false), r"\pair{1000}", true);
        assert_eq!(ids(&engine), [7, 7]);
    }
}

const ACCENTS: &str = r"\def\wide#1{\test{\Umathaccent 0 0 120 {\hbox{\vrule width#1pt height6pt depth1pt}}}}
\wide{10}\wide{10.01}\wide{12.25}\wide{19.5}\wide{19.55}\wide{39}
\test{\Umathaccent fixed 0 0 120 {\hbox{\vrule width39pt height6pt depth1pt}}}";

#[test]
fn wide_accents_use_measured_widths_and_preserve_the_nucleus_advance() {
    let engine = run(
        assembly_font(MathAxis::Horizontal, 1000, 130, false),
        ACCENTS,
        true,
    );
    // XeTeX 0.999995. A 10 pt variant meets the target exactly. The first
    // extender is needed beyond 19.5 pt and contributes to the row height.
    assert_eq!(
        &*engine.outputs["sizes.dat"],
        b"655360,825754,65536\n\
        656015,825754,65536\n\
        802816,825754,65536\n\
        1277952,825754,65536\n\
        1281229,851968,65536\n\
        2555904,851968,65536\n\
        2555904,688128,65536\n"
    );
    let actual: Vec<_> = glyphs(&engine).collect();
    let expected = [7, 2, 9, 2, 9, 2, 9, 2, 3, 9, 2, 3, 3, 3, 9, 4].map(|id| {
        let width = match id {
            2 => 7,
            3 => 3,
            4 => 5,
            _ => 6,
        };
        (id, width * 65536)
    });
    assert_eq!(actual, expected);
}

#[test]
fn bottom_accents_keep_the_original_baseline() {
    let engine = run(
        assembly_font(MathAxis::Horizontal, 1000, 130, false),
        r"\def\boxnucleus{\hbox{\vrule width39pt height6pt depth1pt}}
\test{\Umathaccent bottom 0 0 120 {\boxnucleus}}
\test{\Umathaccent bottom fixed 0 0 120 {\boxnucleus}}",
        true,
    );
    assert_eq!(
        &*engine.outputs["sizes.dat"],
        b"2555904,393216,524288\n2555904,393216,360448\n"
    );
    assert_eq!(
        glyphs(&engine).map(|g| g.0).collect::<Vec<_>>(),
        [2, 3, 3, 3, 9, 4]
    );
}

#[test]
fn horizontal_pieces_share_the_baseline_and_origin_in_pdf() {
    let mut engine = run(
        assembly_font(MathAxis::Horizontal, 1000, 130, false),
        ACCENTS,
        false,
    );
    let page = engine.pdf.pages.get(2).unwrap();
    let pieces: Vec<_> = page
        .ops
        .iter()
        .filter_map(|op| match op {
            PageOp::Native(g) => Some((g.h, g.v, g.word.origins[0])),
            _ => None,
        })
        .collect();
    assert_eq!(pieces.len(), 2);
    assert_eq!(pieces[1].0 - pieces[0].0, 409600); // 7 pt less 0.75 pt overlap
    assert_eq!(pieces[0].1, pieces[1].1);
    assert!(pieces[0].2 > 0);
    assert_eq!(pieces[0].2, pieces[1].2);
    let files = engine.single_page_files(&[2], "test.pdf");
    let doc = lopdf::Document::load_mem(&files[0]).unwrap();
    let stream = doc.get_page_content(doc.get_pages()[&1]);
    assert_eq!(String::from_utf8_lossy(&stream).matches(" Tj").count(), 2);
}

#[test]
fn accent_attachment_and_width_precede_scripts() {
    let engine = run(
        assembly_font(MathAxis::Horizontal, 1000, 130, false),
        r"\catcode94=7 \catcode95=8
\def\A{\Umathaccent 0 0 120 \Umathchar 0 0 65 }
\def\script{\hbox{\vrule width17pt height6pt depth2pt}}
\test{\A^{\script}_{\script}}
\test{\Umathaccent 0 0 32 \Umathchar 0 0 65 }
\test{\Umathaccent 0 0 120 \Umathchar 0 0 32 }",
        false,
    );
    // All four MATH script clearances are zero in this font.
    assert_eq!(
        &*engine.outputs["sizes.dat"],
        b"1572864,767427,524288\n458752,472515,0\n218235,294912,0\n"
    );
    let mut shifts = Vec::new();
    for page in engine.pdf.pages.iter() {
        let mut glyphs = page.ops.iter().filter_map(|op| match op {
            PageOp::Native(g) => Some(g.h),
            _ => None,
        });
        let mark = glyphs.next().unwrap();
        shifts.push(mark - glyphs.next().unwrap());
        assert!(glyphs.next().is_none());
    }
    // Glyph 1 has an odd advance of 333 units. XeTeX halves in design units.
    assert_eq!(shifts, [65536, 120586, -55050]);
}
