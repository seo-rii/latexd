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
            #[cfg(feature = "opentype")]
            (FileKind::TrueType, "oversized.otf") => {
                let mut data = font::font_data().to_vec();
                data.resize(1024 * 1024 + 1, 0);
                data.into()
            }
            #[cfg(feature = "opentype")]
            (FileKind::TrueType, "broken.otf") => b"truncated".as_slice().into(),
            #[cfg(feature = "opentype")]
            (FileKind::TrueType, "faces/two faces.TTC") => {
                // Two face entries sharing the same table directory. Table
                // offsets in a collection are relative to the whole file.
                let mut sfnt = font::font_data().to_vec();
                let count = usize::from(u16::from_be_bytes([sfnt[4], sfnt[5]]));
                for record in sfnt[12..].chunks_exact_mut(16).take(count) {
                    let offset = u32::from_be_bytes(record[8..12].try_into().unwrap());
                    record[8..12].copy_from_slice(&(offset + 20).to_be_bytes());
                }
                let mut bytes = b"ttcf".to_vec();
                for value in [65536u32, 2, 20, 20] {
                    bytes.extend(value.to_be_bytes());
                }
                bytes.extend(sfnt);
                bytes.into()
            }
            _ => return None,
        };
        Some(HostFile {
            path: name.into(),
            data,
        })
    }
}

fn check(body: &str) -> Box<Engine> {
    check_with_modules(body, false)
}

fn check_with_modules(body: &str, lua_large_modules: bool) -> Box<Engine> {
    let config = Config {
        lua_large_modules,
        program: Program::LuaTex,
        ..Config::default()
    };
    let source = format!("\\catcode123=1 \\catcode125=2 \\scrollmode\n{body}\n");
    let mut e = Engine::initex(config, Some(Box::new(Files(source))));
    e.run("query.tex");
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
    e
}

#[cfg(not(feature = "opentype"))]
#[test]
fn fontloader_is_absent_without_opentype() {
    check(r"\directlua{assert(not fontloader)}\end");
}

#[cfg(feature = "opentype")]
#[test]
fn fontloader_reads_metadata_through_the_host_without_installing_a_font() {
    let e = check(
        r#"
\directlua{
    local t,err=fontloader.info("./triangle.ttf")
    assert(t and not err and not t.filename and font.max()==0)
    assert(t.fullname=="Triangle Regular" and t.familyname=="Triangle" and t.fontname=="Triangle-Regular")
    assert(t.units_per_em==1000 and t.italicangle==0)
    local n=t.names[1]
    assert(n.lang=="English (US)" and n.names.family=="Triangle" and n.names.subfamily=="Regular")
    assert(t.pfminfo.hhead_ascent==800 and t.pfminfo.hhead_descent==-200)
    assert(t.pfminfo.os2_xheight==440 and t.pfminfo.os2_capheight==700)
    local faces=fontloader.info("faces/two faces.TTC")
    assert(faces[1].fontname==t.fontname and faces[2].familyname==t.familyname)
    assert(not faces[3] and font.max()==0)
}
\end"#,
    );
    assert_eq!(e.font_ptr, 0);
    let reads = e
        .reads
        .iter()
        .filter(|r| r.kind == FileKind::TrueType)
        .map(|r| r.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(reads, ["triangle.ttf", "faces/two faces.TTC"]);
}

#[cfg(feature = "opentype")]
#[test]
fn fontloader_rejects_non_font_paths_before_asking_the_host() {
    let e = check(
        r#"
\directlua{
    for _,name in ipairs({"","/absolute.ttf","../private.otf","x/../triangle.ttf","C:/test.otf",
        "query.tex","nul.otf","prn.TTF","dir/COM1.ttf","dir/LPT2.otf","x"..string.char(92).."a.otf"}) do
        local v,err=fontloader.info(name)
        assert(not v and type(err)=="string")
    end
    assert(not pcall(fontloader.info,{}))
    local v,err=fontloader.info("missing.otf")
    assert(not v and err=="font loading failed for missing.otf (read error)"..string.char(10))
    v,err=fontloader.info("broken.otf")
    assert(not v and err=="font loading failed for broken.otf"..string.char(10))
}
\end"#,
    );
    let names = e.reads.iter().map(|r| r.name.as_str()).collect::<Vec<_>>();
    assert_eq!(names, ["query.tex", "missing.otf", "broken.otf"]);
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
    assert(f.characters[102].italic==math.floor((351-300)*f.size/1000+0.5))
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

#[cfg(feature = "opentype")]
#[test]
fn large_modules_read_validated_font_data_once_without_loading_code() {
    let e = check(
        r#"\directlua{
        assert(not io.open("triangle.ttf","rb"))
        assert(not lfs.attributes("triangle.ttf"))
    }\end"#,
    );
    assert!(!e.reads.iter().any(|r| r.kind == FileKind::TrueType));
    let e=check_with_modules(r#"\directlua{
        local name="triangle.ttf"
        local f=assert(io.open("./"..name,"rb"))
        local size=assert(lfs.attributes(name,"size"))
        assert(lfs.isfile(name) and kpse.readable_file(name)==name)
        assert(size==EXPECTED and f:seek("end")==size)
        assert(f:seek("set",0)==0 and f:read(4)==string.char(0,1,0,0))
        f:close()
        local g=assert(io.open("faces/two faces.TTC","rb"))
        assert(g:read(4)=="ttcf")
        g:close()
        assert(not io.open(name,"wb") and not loadfile(name))
        for _,bad in ipairs({"../triangle.ttf","/triangle.ttf","NUL.ttf","@font/1/triangle.ttf","broken.otf","oversized.otf"}) do
            assert(not io.open(bad,"rb") and not lfs.attributes(bad))
        end
    }\end"#.replace("EXPECTED",&font::font_data().len().to_string()).as_str(),true);
    let files = e
        .reads
        .iter()
        .filter(|r| r.kind == FileKind::TrueType)
        .map(|r| r.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        files,
        [
            "triangle.ttf",
            "faces/two faces.TTC",
            "broken.otf",
            "oversized.otf"
        ]
    );
}
