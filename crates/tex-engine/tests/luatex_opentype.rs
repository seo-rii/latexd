//! Standalone LuaTeX font requests, with no Lua packages or system fonts.

#![cfg(all(feature = "luatex", feature = "opentype"))]

#[path = "../../tex-opentype/tests/support/font.rs"]
mod font;

use std::sync::Arc;
use tex_engine::pdf::page::PageOp;
use tex_engine::texmf::{NativeHost, Texmf};
use tex_engine::{Config, Engine, FileKind, Program};
use tex_opentype::Tag;

fn run(body: &str) -> Box<Engine> {
    let root = tempfile::tempdir().unwrap();
    // The installed tree is outside the project, as on a user's machine.
    let installed = tempfile::tempdir().unwrap();
    let tree = installed.path().join("texmf");
    let fonts = tree.join("fonts/truetype/test");
    std::fs::create_dir_all(&fonts).unwrap();
    std::fs::write(fonts.join("triangle.ttf"), font::font_data()).unwrap();
    std::fs::write(root.path().join("regular.otf"), font::font_data()).unwrap();
    std::fs::write(
        root.path().join("triangle.tfm"),
        include_bytes!("../../tex-fonts/assets/classic/tfm/cmr10.tfm"),
    )
    .unwrap();
    let source = format!("\\catcode123=1 \\catcode125=2 \\scrollmode\n{body}\n");
    std::fs::write(root.path().join("query.tex"), source).unwrap();
    let host = NativeHost::new(root.path(), Arc::new(Texmf::open([tree])));
    let config = Config {
        program: Program::LuaTex,
        ini: true,
        ..Config::default()
    };
    let mut engine = Engine::initex(config, Some(Box::new(host)));
    engine.run("query.tex");
    engine
}

#[test]
fn lua_names_preserve_features_and_shape_native_pdf_text() {
    let e = run(r#"
\outputmode=1
\font\F="name:Triangle Regular:mode=node;script=latn;language=en;+tlig;+liga;-kern" at 10pt
\font\G="name:Triangle Regular:mode=node;script=latn;language=en;+tlig;+liga;-kern" scaled 1000
\font\H="name:Triangle Regular:mode=harf;-tlig"
\F\shipout\hbox{A---𐀀}
\end"#);
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
    assert_eq!(e.font_ptr, 2);
    let font = e.fnt(1).native.as_ref().unwrap();
    let options = font.options();
    assert_eq!(options.script, Some(Tag(*b"latn")));
    assert_eq!(options.language.as_deref(), Some("en"));
    assert_eq!(options.features, [(Tag(*b"liga"), 1), (Tag(*b"kern"), 0)]);
    assert_eq!(font.mapped_text("---"), "—");
    assert_eq!(e.fnt(2).native.as_ref().unwrap().mapped_text("---"), "---");
    let page = e.pdf.pages.get(0).unwrap();
    let glyphs = page
        .ops
        .iter()
        .filter_map(|op| match op {
            PageOp::Native(run) => Some(&run.word),
            _ => None,
        })
        .flat_map(|word| word.glyphs.iter().map(|g| g.id))
        .collect::<Vec<_>>();
    assert_eq!(glyphs, [2, 8, 9]);
    let doc = lopdf::Document::load_mem(&e.outputs["query.pdf"]).unwrap();
    let fonts = doc.get_page_fonts(doc.get_pages()[&1]).unwrap();
    let font = fonts.values().next().unwrap();
    assert_eq!(font.get(b"Subtype").unwrap().as_name().unwrap(), b"Type0");
    assert!(font.has(b"ToUnicode"));
    assert!(e.ship.dvi.is_empty());
}

#[test]
fn native_text_rounds_the_origin_without_rounding_glyph_advances() {
    for (settings, expected) in [
        (r"\pdfvariable horigin=1in", 72.0),
        (
            r"\pdfvariable horigin=12.345pt \pdfvariable decimaldigits=2",
            12.3,
        ),
    ] {
        let e = run(&format!(
            r#"\outputmode=1 {settings}
\font\F="file:triangle.ttf" at 10pt \F\shipout\hbox{{AA}}\end"#
        ));
        assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
        let doc = lopdf::Document::load_mem(&e.outputs["query.pdf"]).unwrap();
        let stream = doc.get_page_content(doc.get_pages()[&1]);
        let text = std::str::from_utf8(&stream).unwrap();
        let x: Vec<f64> = text
            .lines()
            .filter_map(|line| line.split_once(" Tm "))
            .map(|(matrix, _)| matrix.split_whitespace().nth(4).unwrap().parse().unwrap())
            .collect();
        assert_eq!(x.len(), 2, "{text}");
        assert_eq!(x[0], expected, "{text}");
        let font = e.fnt(1).native.as_ref().unwrap();
        let advance = f64::from(font.glyph_advance(font.glyph_of('A'))) / (65536.0 * 72.27 / 72.0);
        assert!((x[1] - x[0] - advance).abs() < 0.00001, "{text}");
    }
}

#[test]
fn lua_files_bypass_tfm_lookup_and_reuse_even_with_the_same_basename() {
    let e = run(r#"
\font\A=triangle
\font\B=triangle.ttf
\font\C="file:regular:extend=1.25"
\font\D="[regular.otf:0]:+liga"
\font\E="file:triangle.ttf:script=latn"
\immediate\openout1=names.txt
\immediate\write1{\fontname\B,\fontname\C}
\end"#);
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
    assert_eq!(e.font_ptr, 5);
    assert!(e.fnt(1).native.is_none());
    for i in 2..=5 {
        assert!(e.fnt(i).native.is_some());
    }
    assert_eq!(e.fnt(3).native.as_ref().unwrap().options().extend, 81920);
    assert_eq!(
        std::str::from_utf8(&e.outputs["names.txt"]).unwrap().trim(),
        r#""triangle.ttf","file:regular:extend=1.25""#
    );
    let tfms = e
        .reads
        .iter()
        .filter(|r| r.kind == FileKind::Tfm)
        .map(|r| r.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(tfms, ["triangle.tfm"]);
}

#[test]
fn installed_faces_round_trip_without_exposing_or_reopening_the_host_path() {
    let e = run(r#"
\font\F="name:Triangle Regular" at 10pt
\directlua{
    local f=font.getfont(font.id("F"))
    assert(string.sub(f.filename,1,6)=="@font/")
    assert(string.find(f.filename,"triangle.ttf",1,true))
    assert(fontloader.info(f.filename).fontname==f.psname)
    assert(not fontloader.info(f.filename.."/../triangle.ttf"))
    assert(not fontloader.info("@font/0/triangle.ttf"))
    assert(not fontloader.info("@font/2/triangle.ttf"))
    assert(not fontloader.info("@font/1/other.ttf"))
}
\end"#);
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
    assert_eq!(
        e.reads
            .iter()
            .filter(|r| r.kind == FileKind::TrueType)
            .count(),
        1
    );
}

#[test]
fn lua_unsupported_options_are_reported() {
    let e = run(r#"\font\F="file:regular.otf:mode=unknown;shaper=graphite2" \end"#);
    let log = String::from_utf8_lossy(&e.log_file).replace('\n', "");
    assert_eq!(e.history, 1, "{log}");
    assert!(
        log.contains("unsupported OpenType option mode=unknown"),
        "{log}"
    );
    assert!(
        log.contains("unsupported OpenType option shaper=graphite2"),
        "{log}"
    );
}

#[test]
fn lua_dvi_rejects_native_glyphs_without_publishing_an_incomplete_page() {
    let e = run(r#"\outputmode=0 \font\F="[triangle.ttf]" \F\shipout\hbox{A}\end"#);
    let log = String::from_utf8_lossy(&e.log_file).replace('\n', "");
    assert_eq!(e.history, 3, "{log}");
    assert!(log.contains("OpenType fonts require PDF output"), "{log}");
    assert!(e.ship.dvi.is_empty());
    assert_eq!(e.ship.total_pages, 0);
    assert!(!e.outputs.contains_key("query.pdf"));
}

#[test]
fn line_boxes_measure_the_glyphs_instead_of_the_font_ascent() {
    let e = run(r#"
\font\F="file:triangle.ttf" at 16pt
\setbox0=\hbox{\F A}
\directlua{
    local a=font.getfont(font.id("F")).characters[65]
    assert(a.height==\number\ht0)
    assert(a.depth==\number\dp0)
    assert(a.height==\number\fontcharht\F 65)
    assert(a.depth==\number\fontchardp\F 65)
}
\immediate\openout1=box.txt
\immediate\write1{\number\ht0,\number\dp0}
\end"#);
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
    let font = e.fnt(1).native.as_ref().unwrap();
    let a = font.glyph(font.glyph_of('A'));
    assert_ne!(a.height, font.character('A').height);
    assert_ne!(
        (a.height, a.depth),
        (font.metrics().ascent, font.metrics().descent)
    );
    assert_eq!(
        std::str::from_utf8(&e.outputs["box.txt"]).unwrap().trim(),
        format!("{},{}", a.height, a.depth)
    );
}

#[test]
fn written_lua_glyphs_shape_like_native_input() {
    let e = run(r#"
\outputmode=1
\font\F="file:triangle.ttf" at 10pt
\setbox0=\hbox{\F A𐀀}
\setbox1=\hbox{\directlua{
    local g=node.new("glyph")
    g.font=font.id("F")
    g.char=55296 assert(not pcall(node.write,g))
    g.char=65536 g.font=0 assert(not pcall(node.write,g))
    g.font=font.id("F") g.char=65 node.write(g)
    g.char=65536 node.direct.write(g)
    node.free(g)
}}
\ifdim\wd0=\wd1\else\errmessage{width mismatch}\fi
\ifdim\ht0=\ht1\else\errmessage{height mismatch}\fi
\shipout\box0\shipout\box1\end"#);
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
    for number in [0, 1] {
        let page = e.pdf.pages.get(number).unwrap();
        let glyphs: Vec<_> = page
            .ops
            .iter()
            .filter_map(|op| match op {
                PageOp::Native(run) => Some(&run.word),
                _ => None,
            })
            .flat_map(|word| word.glyphs.iter().map(|g| g.id))
            .collect();
        assert_eq!(glyphs, [2, 9]);
    }
}

#[test]
fn kpse_search_uses_logical_names_for_metrics_and_fonts() {
    let e = run(r#"
\directlua{
    assert(kpse.lookup("triangle",{format="tfm"})=="triangle.tfm")
    assert(kpse.lookup("triangle.tfm")=="triangle.tfm")
    assert(kpse.lookup("triangle.tfm",{format="tex"})==nil)
    assert(kpse.find_file("triangle","truetype fonts")=="triangle.ttf")
    assert(kpse.lookup("regular",{format="opentype fonts"})=="regular.otf")
    assert(kpse.lookup("triangle.ttf")=="triangle.ttf")
    assert(kpse.find_file("regular.otf")==nil)
    assert(kpse.lookup("missing.otf")==nil)
    assert(kpse.lookup("../regular.otf")==nil and kpse.lookup("/regular.otf")==nil)
    assert(kpse.lookup("triangle.ttf",{format="opentype fonts"})==nil)
    assert(kpse.show_path("opentype fonts")=="" and lfs.currentdir()==".")
    assert(io.open("triangle.ttf","wb")==nil)
}
\end"#);
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
}

fn callback_font(change: &str) -> Box<Engine> {
    run(&r#"
\outputmode=1
\font\base=triangle.ttf at 10pt
\directlua{callback.register("define_font",function(name,size,id)
    assert(font.max()+1==id)
    local f=font.getfont(font.id("base"))
    f.name=name
    f.filename="triangle.ttf"
    local characters={}
    for c,g in pairs(f.characters) do characters[c]=g end
    f.characters=characters
    f.parameters.space=12345.75 MUTATE
    return f
end)}
\font\demo="file:alias.ttf:mode=node;script=latn;+tlig" at 10pt\relax
\ifnum\directlua{tex.sprint(font.max())}=2
    \demo
    \directlua{
        local f=font.getfont(font.current())
        assert(f.size==655360 and f.psname=="Triangle-Regular")
        assert(f.characters[65].index==2 and f.parameters.space==12346)
    }
    \shipout\hbox{A---𐀀}
\fi
\end"#
        .replace("MUTATE", change))
}

#[test]
fn define_font_can_install_a_real_face_with_its_parameters_and_features() {
    let e = callback_font("");
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
    assert_eq!(e.font_ptr, 2);
    let font = e.fnt(2).native.as_ref().unwrap();
    assert_eq!(font.options().script, Some(Tag(*b"latn")));
    assert_eq!(font.mapped_text("---"), "—");
    let glyphs = e
        .pdf
        .pages
        .get(0)
        .unwrap()
        .ops
        .iter()
        .filter_map(|op| match op {
            PageOp::Native(run) => Some(&run.word),
            _ => None,
        })
        .flat_map(|word| word.glyphs.iter().map(|g| g.id))
        .collect::<Vec<_>>();
    assert_eq!(glyphs, [2, 8, 9]);
    let doc = lopdf::Document::load_mem(&e.outputs["query.pdf"]).unwrap();
    assert_eq!(doc.get_page_fonts(doc.get_pages()[&1]).unwrap().len(), 1);
}

#[test]
fn invalid_native_font_callbacks_cannot_commit_a_partial_font() {
    for change in [
        "f.type='virtual'",
        "f.filename='../triangle.ttf'",
        "f.filename='missing.ttf'",
        "f.format='opentype'",
        "f.psname='Unrelated'",
        "f.subfont=2",
        "f.units_per_em=1024",
        "f.size=0",
        "f.parameters.quad=1e40",
        "f.characters[65].index=1",
        "f.characters[65].width=100",
        "f.characters[65].commands={}",
        "f.characters[65].kerns={}",
        "f.characters[65]=nil",
        "f.characters[65536].height=0",
        "f.characters[55296]=f.characters[65]",
        "f.characters[66]=f.characters[65]",
        "f.characters[983041]=f.characters[65] f.characters[983041].tounicode='DC00'",
        "f.characters[983041]=f.characters[65] f.characters[983041].tounicode='00410042'",
    ] {
        let e = callback_font(change);
        let log = String::from_utf8_lossy(&e.log_file);
        assert!(
            log.contains("unsupported Lua font table"),
            "{change}: {log}"
        );
        assert_eq!(e.font_ptr, 1, "{change}");
        assert_eq!(e.fnt(1).native.as_ref().unwrap().glyph_of('A'), 2);
    }
}

#[test]
fn native_callback_private_slots_select_glyphs_and_supply_unicode() {
    let e = run(r#"
\outputmode=1
\font\base=triangle.ttf at 10pt
\directlua{callback.register("define_font",function(name,size,id)
    local f=font.getfont(font.id("base"))
    f.name=name f.filename="triangle.ttf"
    local chars={}
    for code,glyph in pairs(f.characters) do chars[code]=glyph end
    f.characters=chars
    chars[983041]={index=2,width=chars[65].width,height=chars[65].height,tounicode="D800DC00"}
    local metric=chars[65536]
    chars[983042]={index=0,width=metric.width,height=metric.height,unicode=65533}
    f.parameters[8]=412345.25
    return f
end)}
\font\demo=private at 10pt\relax \demo
\directlua{
    local f=font.getfont(font.current())
    local count=0
    for c,g in pairs(f.characters) do count=count+1 end
    assert(count==11 and f.parameters[8]==412345)
    assert(f.characters[983042].index==0)
    local g=f.characters[983041]
    assert(g.index==2 and g.unicode==65536 and g.tounicode=="D800DC00")
    assert(not font.getfont(font.id("base")).characters[983041])
}
\iffontchar\demo 983041\relax\else\errmessage{missing private glyph}\fi
\iffontchar\demo 983042\relax\else\errmessage{missing private glyph zero}\fi
\iffontchar\demo 983043\relax\errmessage{unassigned private slot}\fi
\tracinglostchars=3
\setbox2=\hbox{\char983042}
\setbox0=\hbox{\char983041 x}
\setbox1=\hbox{\base Ax}
\ifdim\wd0=\wd1\else\errmessage{private advance}\fi
\shipout\box0\end"#);
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
    let font = e.fnt(2).native.as_ref().unwrap();
    assert_eq!(font.mapped_text("\u{f0001}x"), "𐀀x");
    let page = e.pdf.pages.get(0).unwrap();
    let glyphs: Vec<_> = page
        .ops
        .iter()
        .filter_map(|op| match op {
            PageOp::Native(run) => Some(&run.word),
            _ => None,
        })
        .flat_map(|word| word.glyphs.iter().map(|g| g.id))
        .collect();
    assert_eq!(glyphs, [2, 4]);
}

#[test]
fn native_filters_see_protected_output_slots_after_substitution() {
    let e = run(r#"
\font\F="file:triangle.ttf:+tlig" at 10pt
\directlua{
    seen=0
    callback.register("hpack_filter",function(head)
        local expected={65,8212,65536}
        for g,c,f in node.traverse_glyph(head) do
            seen=seen+1
            assert(f==font.id("F") and c==expected[seen])
            assert(g.subtype==256 and node.is_char(g)==false)
        end
        for g in node.traverse_char(head) do error("unexpected character") end
        return head
    end)
}
\setbox0=\hbox{\F A---𐀀}
\directlua{assert(seen==3)}
\end"#);
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
}
