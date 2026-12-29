//! No system fonts are needed. The same tiny font exercises the library and the engine.

#![cfg(feature = "opentype")]

#[path = "../../tex-opentype/tests/support/font.rs"]
mod font;

use std::sync::Arc;

use tex_engine::texmf::{NativeHost, Texmf};
use tex_engine::{Config, Engine, FileKind, Program};

fn run(source: &str) -> Box<Engine> {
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
        xdv: true,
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
