//! Detached font snapshots. Classic metric values checked with LuaHBTeX 1.17.
#![cfg(feature = "luatex")]

#[cfg(feature = "opentype")]
#[path = "../../tex-opentype/tests/support/font.rs"]
mod font;

use tex_engine::{Config, Engine, FileKind, Host, HostFile, Program};

struct Files(String);
impl Host for Files {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        let data = match (kind, name) {
            (FileKind::Tex, "query.tex") => self.0.as_bytes().into(),
            (FileKind::Tfm, "cmr10.tfm") => {
                include_bytes!("../../tex-fonts/assets/classic/tfm/cmr10.tfm")
                    .as_slice()
                    .into()
            }
            #[cfg(feature = "opentype")]
            (FileKind::TrueType, "triangle.ttf") => font::font_data(),
            _ => return None,
        };
        Some(HostFile {
            path: name.into(),
            data,
        })
    }
}

fn check(body: &str) {
    let config = Config {
        program: Program::LuaTex,
        ..Config::default()
    };
    let source = format!("\\catcode123=1 \\catcode125=2 \\scrollmode\n{body}\n");
    let mut e = Engine::initex(config, Some(Box::new(Files(source))));
    e.run("query.tex");
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
}

#[test]
fn classic_fonts_resolve_by_control_sequence_and_snapshot_their_parameters() {
    check(
        r#"
\font\F=cmr10 at 12pt \let\alias\F \F
\fontdimen9\F=9pt
\directlua{
    local id=font.current()
    assert(id==1 and font.max()==1 and font.id("F")==id and font.id("alias")==id)
    assert(font.id("cmr10")==-1 and font.id("font")==-1 and font.id("nullfont")==0)
    assert(not font.getfont(0) and not font.getfont(2) and not font.getparameters(-1))
    assert(not pcall(font.id,1) and not pcall(font.getfont,"F"))
    local t=token.create("F")
    assert(t.command==109 and t.cmdname=="set_font" and t.index==id and t.mode==id)
    saved=font.getfont(id)
    assert(saved.name=="cmr10" and saved.type=="real" and saved.format=="unknown")
    assert(saved.checksum==1274110073 and saved.designsize==655360 and saved.size==786432)
    local p=font.getparameters(id)
    assert(p.space==262144 and p.space_stretch==131072 and p.space_shrink==87381)
    assert(p.quad==786434 and p.x_height==338602 and p.extra_space==87381 and p.slant==0)
    assert(p[1]==nil and p[8]==0 and p[9]==589824)
    local g=saved.characters[65]
    assert(g.width==589825 and g.height==537394 and g.depth==0)
    assert(not saved.characters[128] and not saved.characters[-1])
    g.width=5
    p.space=99
    assert(font.fonts[id].characters[65].width==589825 and font.getparameters(id).space==262144)
}
\fontdimen2\F=3pt \font\B=cmr10 \relax
\directlua{
    assert(saved.parameters.space==262144 and saved.characters[65].width==5)
    assert(saved.characters[102].italic==61167 and font.getcopy(1).parameters.space==196608)
    local n=0
    for id,f in font.each() do n=n+1 assert(id==n and f.name=="cmr10") end
    assert(n==2)
}
\end"#,
    );
}

#[cfg(feature = "opentype")]
#[test]
fn native_metadata_uses_the_loaded_face_and_real_unicode_glyphs() {
    check(
        r#"
\font\F="file:triangle.ttf:script=latn;+tlig" at 10pt \F
\directlua{
    local f=font.getfont(font.id("F"))
    assert(f.name=="file:triangle.ttf:script=latn;+tlig" and f.filename=="./triangle.ttf")
    assert(f.psname=="Triangle-Regular" and f.format=="truetype" and f.units_per_em==1000)
    assert(f.subfont==1 and f.size==655360 and f.embedding=="subset")
    assert(f.parameters.quad==655360 and font.getparameters(1)[8]==f.parameters[8])
    local a=f.characters[65]
    assert(a.width==458752 and a.index==2 and a.name=="A" and a.tounicode=="0041")
    assert(f.characters[102].italic==33422)
    assert(not f.characters[90] and not f.characters[55296] and not f.characters[1114112])
    local count=0
    for code,glyph in pairs(f.characters) do
        count=count+1
        assert(code==glyph.unicode)
    end
    assert(count==9)
    local s=f.characters[65536]
    assert(s.index==9 and s.unicode==65536 and s.tounicode=="D800DC00")
}
\end"#,
    );
}
