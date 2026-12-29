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
    let mut table = font::words(&[1, 0, 10, 0, 0, 70, 50, 1500, 2000]);
    table.extend(font::words(&[0; 102]));
    table.extend(font::words(&[60]));
    std::fs::write(
        root.path().join("math.otf"),
        font::build_font(3, 10, Some(table)),
    )
    .unwrap();
    std::fs::create_dir_all(&fonts).unwrap();
    std::fs::write(fonts.join("triangle.ttf"), font::font_data()).unwrap();
    std::fs::write(fonts.join("regular.otf"), font::font_data()).unwrap();
    std::fs::write(
        root.path().join("symbol.ttf"),
        font::encoded_font_data(3, 0),
    )
    .unwrap();
    let mut restricted = font::font_data().to_vec();
    let table = restricted[12..]
        .as_chunks::<16>()
        .0
        .iter()
        .find(|entry| &entry[..4] == b"OS/2")
        .unwrap();
    let offset = u32::from_be_bytes(table[8..12].try_into().unwrap()) as usize;
    restricted[offset + 8..offset + 10].copy_from_slice(&2u16.to_be_bytes());
    std::fs::write(root.path().join("restricted.ttf"), restricted).unwrap();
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
fn bracketed_font_files_accept_the_extensionless_names_used_by_latex() {
    let engine = run(r#"
\font\F="[regular]:mapping=tex-text;" at 10pt
\font\G="[triangle]"
\W{\fontname\F,\the\XeTeXfonttype\F,\the\XeTeXfonttype\G}
\end
"#);
    check(&engine, &["\"[regular]:mapping=tex-text;\",2,2"]);
    for file in ["regular.otf", "triangle.ttf"] {
        assert!(engine.reads.iter().any(|r| r.name == file));
    }
}

#[test]
fn extra_directories_contribute_font_names_without_expanding_file_search() {
    use tex_engine::Host;
    use tex_opentype::FontRequest;
    let root = tempfile::tempdir().unwrap();
    let fonts = root.path().join("fonts");
    let nested = fonts.join("family");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("regular.ttf"), font::font_data()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&fonts, nested.join("loop")).unwrap();
    let trees = Arc::new(Texmf::default().with_font_directories([fonts]));
    let mut host = NativeHost::new(root.path(), trees.clone());
    let place = FontRequest::parse("Triangle").unwrap().place;
    let found = host.find_font(&place, 0).unwrap();
    assert_eq!(found.full_name, "Triangle Regular");
    assert!(host.read("regular.ttf", FileKind::TrueType).is_none());
    assert!(host.read(&found.path, FileKind::TrueType).is_some());
    let mut second = NativeHost::new(root.path(), trees);
    assert_eq!(second.find_font(&place, 0).unwrap().path, found.path);
}

#[test]
fn math_parameters_follow_text_dimensions_and_scale_only_design_units() {
    let engine = run(r#"
\font\M="[math.otf]:script=math;extend=2" at 10pt
\font\T="[triangle.ttf]"
\W{\number\fontdimen9\M,\number\fontdimen10\M,\number\fontdimen11\M}
\W{\number\fontdimen12\M,\number\fontdimen13\M,\number\fontdimen65\M}
\end
"#);
    check(&engine, &["65,70,50", "983040,1310720,60"]);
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
fn native_hyphenation_uses_scalar_positions_and_preserves_sources() {
    use tex_engine::pdf::page::PageOp;
    let engine = run_with_output(
        r#"
\font\F="[triangle.ttf]"\F \hyphenchar\F=65
\lccode65536=65536 \patterns{f𐀀1ff}
\lefthyphenmin=2 \righthyphenmin=2 \pretolerance=-1
\rightskip=0pt plus 1fil \linepenalty=10 \hyphenpenalty=50
\hsize=16pt \hfuzz=100pt \hbadness=10000
\W{\the\XeTeXhyphenatablelength}
\shipout\vbox{\noindent\hskip0pt f𐀀ffff\par}
\XeTeXhyphenatablelength=3
\shipout\vbox{\noindent\hskip0pt f𐀀ffff\par}
\end
"#,
        false,
    );
    check(&engine, &["63"]);
    let page = engine.pdf.pages.get(0).unwrap();
    let words = page
        .ops
        .iter()
        .filter_map(|op| match op {
            PageOp::Native(run) => Some(&run.word),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(words.len(), 2);
    assert_eq!(words[0].text.as_ref(), "f𐀀A");
    assert_eq!(words[1].text.as_ref(), "ffff");
    let first = words[0].origins[0];
    assert!(first > 0);
    assert_eq!(&*words[0].origins, &[first, first + 1, 0]);
    assert_eq!(words[1].origins[0], first + 5);
    let spans = engine.source_runs(page, &|file| file.ends_with("query.tex"));
    assert_eq!(
        spans.iter().map(|s| s.end - s.start).collect::<Vec<_>>(),
        [5, 4]
    );
    let unbroken = engine.pdf.pages.get(1).unwrap();
    assert!(
        unbroken
            .ops
            .iter()
            .any(|op| matches!(op, PageOp::Native(run) if &*run.word.text == "f𐀀ffff"))
    );
}

#[test]
fn native_discretionaries_reshape_only_the_text_retained_on_each_line() {
    use tex_engine::pdf::page::PageOp;
    let engine = run_with_output(
        r#"
\font\F="[triangle.ttf]"\F \hyphenchar\F=65
\lefthyphenmin=2 \righthyphenmin=2 \pretolerance=-1
\rightskip=0pt plus 1fil \linepenalty=10 \hyphenpenalty=50
\hyphenation{ff-ff-ff}
\hsize=13pt
\shipout\vbox{\noindent\hskip0pt ffffff\par}
\shipout\vbox{\noindent\hskip0pt ff\-ffff\par}
\shipout\vbox{\noindent\hskip0pt ff\discretionary{A}{f}{x}fff\par}
\hsize=100pt
\shipout\vbox{\noindent\hskip0pt ff\discretionary{A}{f}{x}fff ffffff\par}
\font\M="[triangle.ttf]:mapping=tex-text"\M \hyphenchar\M=45
\hsize=13pt \XeTeXdashbreakstate=1
\shipout\vbox{\noindent\hskip0pt ff--ffff\par}
\end
"#,
        false,
    );
    check(&engine, &[]);
    let text = |page| {
        engine
            .pdf
            .pages
            .get(page)
            .unwrap()
            .ops
            .iter()
            .filter_map(|op| match op {
                PageOp::Native(run) => Some(&*run.word.text),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for i in 0..3 {
        assert_eq!(text(i), ["ffA", "ffff"]);
    }
    assert_eq!(text(3), ["ffxfff", "ffffff"]);
    assert_eq!(text(4), ["ff--", "ffff"]);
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
fn native_pdf_and_standalone_pages_retain_glyphs_and_source_positions() {
    let mut engine = run_with_output(
        r#"
\font\F="[triangle.ttf]" at 10pt\F
\shipout\hbox{Af𐀀}
\shipout\hbox{Af𐀀}
\XeTeXgenerateactualtext=1
\shipout\hbox{Af𐀀}
\end"#,
        false,
    );
    check(&engine, &[]);
    let pdf = &engine.outputs["query.pdf"];
    let document = lopdf::Document::load_mem(pdf).unwrap();
    let pages = document.get_pages();
    assert_eq!(pages.len(), 3);
    let mut fonts = vec![];
    for page in pages.values() {
        let page_fonts = document.get_page_fonts(*page).unwrap();
        let font = page_fonts.get(b"N0".as_slice()).unwrap();
        assert_eq!(font.get(b"Subtype").unwrap().as_name().unwrap(), b"Type0");
        assert!(font.has(b"ToUnicode"));
        fonts.push(font.get(b"ToUnicode").unwrap().as_reference().unwrap());
        let stream = document.get_page_content(*page);
        let text = String::from_utf8_lossy(&stream);
        assert_eq!(text.matches(" Tj").count(), 3);
    }
    assert!(fonts.iter().all(|&font| font == fonts[0]));
    let actual = document.get_page_content(pages[&3]);
    assert!(String::from_utf8_lossy(&actual).contains("/ActualText <FEFF00410066D800DC00>"));
    let digests = engine.page_digests(&[0, 1, 2]);
    assert_eq!(digests[0], digests[1]);
    assert_ne!(digests[0], digests[2]);
    let runs = engine.source_runs(engine.pdf.pages.get(0).unwrap(), &|path| {
        path.ends_with("query.tex")
    });
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].end - runs[0].start, "Af𐀀".len() as u32);
    let rect = runs[0].rect;
    assert!(rect.left < rect.right && rect.top < rect.bottom);
    let files = engine.single_page_files(&[0, 2], "query.pdf");
    assert_eq!(files.len(), 2);
    for bytes in files {
        let file = lopdf::Document::load_mem(&bytes).unwrap();
        let preview = file.get_pages();
        assert_eq!(preview.len(), 1);
        assert!(
            file.get_page_fonts(preview[&1])
                .unwrap()
                .contains_key(b"N0".as_slice())
        );
    }
}

#[test]
fn embedding_failure_cannot_return_a_partial_page() {
    let mut e = run_with_output(
        r#"\font\F="[restricted.ttf]" \F\shipout\hbox{Af}\end"#,
        false,
    );
    assert_eq!(e.history, 3);
    assert!(!e.outputs.contains_key("query.pdf"));
    assert!(!String::from_utf8_lossy(&e.log_file).contains("Output written on"));
    assert!(e.single_page_files(&[0], "query.pdf").is_empty());
}

#[test]
fn explicit_glyphs_are_isolated_from_shaping_and_actual_text() {
    let e = run(r#"
\font\F="[triangle.ttf]:extend=1.2" at 10pt\F
\XeTeXgenerateactualtext=1
\setbox0=\hbox{\XeTeXglyph\XeTeXcharglyph65 }
\W{\number\wd0,\number\ht0,\number\dp0}
\shipout\hbox{A\XeTeXglyph2 A}
\shipout\box0
\end"#);
    check(&e, &["458752,524288,131071"]);
    let glyph = [253, 0, 7, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];
    assert_eq!(
        e.ship
            .dvi
            .windows(glyph.len())
            .filter(|w| *w == glyph)
            .count(),
        2
    );
    let text = [254, 0, 1, 0, 65];
    assert_eq!(
        e.ship
            .dvi
            .windows(text.len())
            .filter(|w| *w == text)
            .count(),
        2
    );
}

#[test]
fn explicit_glyphs_check_the_number_and_the_current_font() {
    let e = run(r#"
\setbox0=\hbox{\XeTeXglyph27 }
\font\F="[triangle.ttf]" at 10pt\F
\shipout\hbox{\XeTeXglyph-1 \XeTeXglyph65536 \XeTeXglyph65535 }
\end"#);
    let log = String::from_utf8_lossy(&e.log_file);
    assert!(
        log.contains(r"Cannot use \XeTeXglyph with nullfont; not a native platform font"),
        "{log}"
    );
    assert!(log.contains("Bad glyph number (-1)."), "{log}");
    assert!(log.contains("Bad glyph number (65536)."), "{log}");
    let ids: Vec<_> = e.native_words.iter().map(|w| w.glyphs[0].id).collect();
    assert_eq!(ids, [0, 0, 65535]);
}

#[test]
fn explicit_glyphs_retain_pdf_mapping_and_source_even_without_text() {
    let e = run_with_output(
        r#"
\font\F="[triangle.ttf]" at 10pt\F
\XeTeXgenerateactualtext=1
\shipout\hbox{\XeTeXglyph2 }
\shipout\hbox{\XeTeXglyph65535 }
\end"#,
        false,
    );
    check(&e, &[]);
    let doc = lopdf::Document::load_mem(&e.outputs["query.pdf"]).unwrap();
    let page = doc.get_pages()[&1];
    let stream = doc.get_page_content(page);
    assert!(!String::from_utf8_lossy(&stream).contains("/ActualText"));
    let fonts = doc.get_page_fonts(page).unwrap();
    let font = fonts.get(b"N0".as_slice()).unwrap();
    let cmap = font.get(b"ToUnicode").unwrap().as_reference().unwrap();
    let stream = doc.get_object(cmap).unwrap().as_stream().unwrap();
    let data = stream
        .decompressed_content()
        .unwrap_or_else(|_| stream.content.clone());
    assert!(String::from_utf8_lossy(&data).contains("<0001> <0041>"));
    let runs = e.source_runs(e.pdf.pages.get(0).unwrap(), &|path| {
        path.ends_with("query.tex")
    });
    assert_eq!(runs.len(), 1);
    assert!(runs[0].rect.left < runs[0].rect.right);
}

#[test]
fn unicode_breaks_keep_source_offsets_and_skip_restricted_mode() {
    let engine = run(r#"
\font\F="[triangle.ttf]"\F
\hsize=200pt \rightskip=0pt plus1fil \tracinglostchars=0
{\XeTeXlinebreaklocale "ja" }
\setbox0=\vbox{\noindent A中𐀀f\par}
\setbox1=\hbox{A中𐀀f}
\XeTeXlinebreaklocale ""
\setbox2=\vbox{\noindent A中𐀀f\par}
\W{done}
\end
"#);
    check(&engine, &["done"]);
    let words: Vec<_> = engine.native_words.iter().collect();
    let text: Vec<&str> = words.iter().map(|word| word.text.as_ref()).collect();
    assert_eq!(text, ["A", "中", "𐀀f", "A中𐀀f", "A中𐀀f"]);
    let first = words[0].origins[0];
    assert_ne!(first, 0);
    assert_eq!(&*words[1].origins, &[first + 1]);
    assert_eq!(&*words[2].origins, &[first + 4, first + 8]);
}

#[test]
fn line_break_locales_distinguish_kana_and_punctuation() {
    // XeTeX 0.999995. In all modes the wide opening bracket stays
    // with the following kana, and may start a line after Latin text.
    let strict = "A|「ぁっ」|中ッ|中々|文〜|語・|文？";
    let regular = "A|「ぁ|っ」|中|ッ|中々|文〜|語・|文？";
    for (locale, expected) in [
        ("ja", regular),
        ("ko_KR", regular),
        ("en", strict),
        ("zh", strict),
        ("ja-JP-u-lb-strict", strict),
        ("ja@lb=normal", "A|「ぁ|っ」|中|ッ|中々|文|〜|語・|文？"),
        (
            "zh-Hans-u-lb-loose",
            "A|「ぁ|っ」|中|ッ|中|々|文|〜|語|・|文|？",
        ),
        ("en@lb=loose", "A|「ぁ|っ」|中|ッ|中|々|文〜|語・|文？"),
        ("", "A「ぁっ」中ッ中々文〜語・文？"),
    ] {
        let engine = run(&format!(
            r#"
\font\F="[triangle.ttf]"\F
\hsize=200pt \rightskip=0pt plus1fil \tracinglostchars=0
{{\XeTeXlinebreaklocale "{locale}" }}
\setbox0=\vbox{{\noindent A「ぁっ」中ッ中々文〜語・文？\par}}
\W{{done}}\end"#
        ));
        check(&engine, &["done"]);
        let text: Vec<_> = engine
            .native_words
            .iter()
            .map(|w| w.text.as_ref())
            .collect();
        assert_eq!(text.join("|"), expected, "{locale}");
    }
}

#[test]
fn a_format_keeps_the_break_style_and_utf8_origins() {
    let engine = run(r#"\XeTeXlinebreaklocale "ja@lb=loose" \dump"#);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("triangle.ttf"), font::font_data()).unwrap();
    std::fs::write(
        root.path().join("check.tex"),
        r#"
\font\F="[triangle.ttf]"\F
\hsize=300pt \rightskip=0pt plus1fil \tracinglostchars=0
\setbox0=\vbox{\noindent A𛅐ぁ゙っカA「猫」B(犬)A〈猫〉B字‐A‐語1％2＄3\par}
\end"#,
    )
    .unwrap();
    let host = NativeHost::new(root.path(), Arc::new(Texmf::default()));
    let mut restored = Engine::from_format(
        Config::default(),
        Some(Box::new(host)),
        &engine.outputs["query.fmt"],
    )
    .unwrap();
    restored.run("check.tex");
    assert_eq!(
        restored.history,
        0,
        "{}",
        String::from_utf8_lossy(&restored.log_file)
    );
    let words: Vec<_> = restored.native_words.iter().collect();
    let text: Vec<&str> = words.iter().map(|w| w.text.as_ref()).collect();
    assert_eq!(
        text.join("|"),
        "A|𛅐|ぁ゙|っ|カ|A|「猫」|B(犬)A|〈猫〉|B|字|‐A‐|語|1|％2＄|3"
    );
    let first = words[0].origins[0];
    assert_ne!(first, 0);
    assert_eq!(&*words[1].origins, &[first + 1]);
    assert_eq!(&*words[2].origins, &[first + 5, first + 8]);
    assert_eq!(&*words[3].origins, &[first + 11]);
}

#[test]
fn a_format_keeps_the_unicode_break_mode() {
    let engine = run(r#"\XeTeXlinebreaklocale "en" \dump"#);
    let restored =
        Engine::from_format(Config::default(), None, &engine.outputs["query.fmt"]).unwrap();
    assert!(restored.unicode_line_breaks);
}
