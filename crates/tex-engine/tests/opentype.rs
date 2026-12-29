//! No system fonts are needed. The same tiny font exercises the library and the engine.

#![cfg(feature = "opentype")]

#[path = "../../tex-opentype/tests/support/font.rs"]
mod font;

use std::sync::Arc;

use tex_engine::texmf::{NativeHost, Texmf};
use tex_engine::{Config, Engine, FileKind, Program};

fn run(source: &str) -> Box<Engine> {
    run_with_output(source, true)
}

fn run_with_output(source: &str, xdv: bool) -> Box<Engine> {
    let root = tempfile::tempdir().unwrap();
    let tree = root.path().join("texmf");
    let fonts = tree.join("fonts/truetype/test");
    std::fs::create_dir_all(&fonts).unwrap();
    std::fs::write(fonts.join("triangle.ttf"), font::font_data()).unwrap();
    std::fs::write(
        root.path().join("symbol.ttf"),
        font::encoded_font_data(3, 0),
    )
    .unwrap();
    std::fs::write(root.path().join("bad.ttf"), b"truncated").unwrap();
    let preamble = r"\catcode 123=1 \catcode 125=2 \scrollmode
\immediate\openout1=answers.txt
\def\W{\immediate\write1}
";
    std::fs::write(root.path().join("query.tex"), preamble.to_owned() + source).unwrap();
    let host = NativeHost::new(root.path(), Arc::new(Texmf::open([tree])));
    let config = Config {
        program: Program::XeTex,
        ini: true,
        xdv,
        ..Config::default()
    };
    let mut engine = Engine::initex(config, Some(Box::new(host)));
    engine.run("query.tex");
    engine
}

fn check(engine: &Engine, expected: &[&str]) {
    let log = String::from_utf8_lossy(&engine.log_file);
    assert_eq!(engine.history, 0, "{log}");
    let output = std::str::from_utf8(&engine.outputs["answers.txt"]).unwrap();
    assert_eq!(output.lines().collect::<Vec<_>>(), expected, "{log}");
}

#[test]
fn native_parameters_and_identifiers_share_the_font_table() {
    let engine = run(r#"
\font\F="[triangle.ttf]" at 10pt
\fontdimen2\F=3pt
\fontdimen9\F=4pt
\font\G="[triangle.ttf]" scaled 1000
\font\H="[triangle.ttf]:extend=1.2" at 10pt
\font\J="Triangle" scaled 1250
\W{\fontname\F}
\W{\fontname\J}
\W{\ifx\F\G same\else bad\fi,\ifx\G\H bad\else different\fi}
\W{\the\fontdimen2\G,\the\fontdimen9\F,\the\fontdimen6\J}
\W{\number\fontcharwd\F 65,\number\fontcharwd\H 65,\number\fontcharwd\J 65}
\W{\the\XeTeXfonttype\F,\the\XeTeXfonttype\nullfont}
\end
"#);
    check(
        &engine,
        &[
            "\"[triangle.ttf]\"",
            "\"Triangle Regular\" at 12.5pt",
            "same,different",
            "3.0pt,4.0pt,12.5pt",
            "458752,550502,573440",
            "2,0",
        ],
    );
    assert_eq!(engine.font_ptr, 3);
    let file = engine
        .reads
        .iter()
        .find(|r| r.name == "triangle.ttf")
        .unwrap();
    assert_eq!(file.kind, FileKind::TrueType);
    assert_eq!(file.consumed, usize::MAX);
    assert!(!file.is_still_valid(Some(&Arc::from(&b"changed"[..]))));
}

#[test]
fn a_glyph_index_is_not_a_character_code() {
    let engine = run(r#"
\font\F="[triangle.ttf]"\F
\W{\the\XeTeXcountglyphs\F,\the\XeTeXfirstfontchar\F,\the\XeTeXlastfontchar\F}
\W{\iffontchar\F "10000 yes\else no\fi,\iffontchar\F 90 yes\else no\fi}
\W{\the\XeTeXcharglyph"10000,\the\XeTeXcharglyph90,\number\fontcharwd\F90}
\W{\the\XeTeXglyphindex"A" ,\XeTeXglyphname\F2,\XeTeXglyphname\F1000!}
\W{\number\XeTeXglyphbounds3 \XeTeXcharglyph102,\number\fontcharic\F102}
\W{\the\XeTeXOTcountscripts\F,\the\XeTeXOTscripttag\F0}
\W{\the\XeTeXOTcountlanguages\F "6C61746E,\the\XeTeXOTlanguagetag\F "6C61746E 0}
\W{\the\XeTeXOTcountfeatures\F "6C61746E 0,\the\XeTeXOTfeaturetag\F "6C61746E 0 0}
\W{\the\XeTeXOTfeaturetag\F "6C61746E "54524B20 1,\the\XeTeXOTfeaturetag\F 0 0 99}
\font\S="[symbol.ttf]"
\W{\the\XeTeXfirstfontchar\S,\the\XeTeXlastfontchar\S}
\end
"#);
    check(
        &engine,
        &[
            "10,32,65536",
            "yes,no",
            "9,0,393216",
            "2,A,!",
            "-33422,33422",
            "1,1818326126",
            "2,1414679328",
            "2,1818847073",
            "1801810542,0",
            "0,0",
        ],
    );
}

#[test]
fn a_failed_probe_leaves_nullfont_and_native_fonts_prevent_a_dump() {
    let engine = run(r#"
\suppressfontnotfounderror=1
\font\A="[bad.ttf]"
\font\B="[missing.otf]"
\font\C="[triangle.ttf:8]"
\W{\fontname\A,\fontname\B,\fontname\C}
\end
"#);
    check(&engine, &["nullfont,nullfont,nullfont"]);
    assert_eq!(engine.font_ptr, 0);
    let engine = run(r#"\font\F="[triangle.ttf]" \dump"#);
    assert!(engine.history >= 2);
    assert!(!engine.outputs.contains_key("query.fmt"));
    assert!(String::from_utf8_lossy(&engine.log_file).contains("with native fonts"));
}

#[test]
fn words_keep_clusters_and_source_origins_across_copy_and_unboxing() {
    let engine = run(r#"
\font\F="[triangle.ttf]" at 10pt\F
\setbox0=\hbox{A}
\setbox1=\copy0
\setbox2=\hbox{\unhbox0 f}
\W{\number\wd1,\number\wd2,\number\ht2,\number\dp2}
\XeTeXuseglyphmetrics=1
\setbox3=\hbox{A{}\char102 }
\W{\number\wd3,\number\ht3,\number\dp3}
\shipout\box1
\shipout\box2
\XeTeXgenerateactualtext=1
\shipout\hbox{A𐀀f}
\end
"#);
    check(&engine, &["458752,655360,524288,131071", "655360,472515,0"]);
    let words = &engine.native_words;
    assert_eq!(words.get(0).unwrap().text.as_ref(), "Af");
    assert_eq!(words.get(1).unwrap().text.as_ref(), "A");
    let run = words.iter().last().unwrap();
    assert_eq!(run.text.as_ref(), "A𐀀f");
    let glyphs: Vec<_> = run.glyphs.iter().map(|g| (g.id, g.cluster)).collect();
    assert_eq!(glyphs, [(2, 0), (9, 1), (3, 5)]);
    assert_eq!(run.origins.len(), 3);
    assert!(run.origins[0] > 0);
    assert_eq!(run.origins[1], run.origins[0] + 1);
    assert_eq!(run.origins[2], run.origins[0] + 5);
    let text = [254, 0, 4, 0, 65, 0xd8, 0, 0xdc, 0, 0, 102];
    assert!(
        engine
            .ship
            .dvi
            .windows(text.len())
            .any(|bytes| bytes == text)
    );
}

#[test]
fn mapped_text_in_xdv_uses_the_result_of_the_mapping() {
    let engine = run(r#"
\font\F="[triangle.ttf]:mapping=tex-text" at 10pt\F
\XeTeXgenerateactualtext=1
\setbox0=\hbox{A---x}\W{\number\wd0}
\shipout\box0
\end
"#);
    check(&engine, &["1179648"]);
    let word = engine.native_words.get(0).unwrap();
    assert_eq!(word.text.as_ref(), "A---x");
    assert_eq!(word.glyphs[2].cluster, 4);
    let text = [254, 0, 3, 0, 65, 0x20, 0x14, 0, 120];
    assert!(
        engine
            .ship
            .dvi
            .windows(text.len())
            .any(|bytes| bytes == text)
    );
}

#[test]
fn native_pdf_output_stops_instead_of_losing_glyphs() {
    let engine = run_with_output(r#"\font\F="[triangle.ttf]"\F\shipout\hbox{A}\end"#, false);
    assert_eq!(engine.history, 3);
    assert!(String::from_utf8_lossy(&engine.log_file).contains("Native fonts require XDV"));
    assert!(!engine.outputs.contains_key("query.pdf"));
}
