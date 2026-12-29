#![cfg(feature = "luatex")]
//! Lua data access uses the same host and dependency records as TeX input.

use tex_engine::{Config, Engine, FileKind, Host, HostFile, Program};

#[test]
fn lookup_attributes_and_raw_reads_share_one_record_for_each_hit_or_miss() {
    struct Project;
    impl Host for Project {
        fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
            assert_eq!(kind, FileKind::Tex);
            let data: &[u8] = match name {
                "check.tex" => {
                    br#"\catcode123=1 \catcode125=2
\directlua{
    local path=assert(kpse.find_file("./data/UnicodeData.txt","tex"))
    assert(path=="data/UnicodeData.txt")
    assert(lfs.attributes(path,"size")==5)
    local f=assert(io.open(path,"rb"))
    assert(f:read("*a")==string.char(65,0,255,10,66))
    assert(f:seek("set",0)==0)
    assert(f:read()==string.char(65,0,255))
    assert(f:read()=="B" and f:read()==nil and f:seek()==5)
    assert(f:close())
    local stem="config"
    assert(kpse.find_file(stem..".tex")=="config.tex")
    assert(lfs.attributes(stem..".tex").mode=="file")
    local data=assert(io.open(stem..".tex"))
    assert(data:read(0)=="" and data:read(2)=="al" and data:read("*L")=="pha"..string.char(10))
    assert(data:read(99)=="beta"..string.char(10))
    assert(data:read(0)==nil and data:read(1)==nil and data:close())
    assert(kpse.find_file("config","tex")=="config.tex")
    local lines=io.lines("config.tex")
    assert(lines()=="alpha" and lines()=="beta" and lines()==nil)
    assert(kpse.find_file("absent.tex","tex")==nil)
    assert(io.open("./absent.tex","r")==nil)
    assert(lfs.attributes("absent.tex")==nil)
    assert(loadfile(path)==nil and not pcall(dofile,path))
    assert(loadfile("danger.tex")==nil and not pcall(dofile,"danger.tex"))
    assert(io.open("../private.txt")==nil and io.open("folder/../other.txt")==nil)
    assert(io.open("/outside.txt")==nil and io.open("bad.exe")==nil)
    assert(io.open("write.txt","w")==nil)
}
\end"#
                }
                "data/UnicodeData.txt" => b"A\0\xff\nB",
                "config.tex" => b"alpha\nbeta\n",
                "absent.tex" => return None,
                _ => panic!("unexpected host request: {name}"),
            };
            Some(HostFile {
                path: name.into(),
                data: data.into(),
            })
        }
    }
    let mut engine = Engine::initex(
        Config {
            program: Program::LuaTex,
            ..Config::default()
        },
        Some(Box::new(Project)),
    );
    engine.run("check");
    assert_eq!(
        engine.history,
        0,
        "{}",
        String::from_utf8_lossy(&engine.log_file)
    );
    let reads: Vec<_> = engine
        .reads
        .iter()
        .map(|r| (r.name.as_str(), r.data.is_some()))
        .collect();
    assert_eq!(
        reads,
        [
            ("check.tex", true),
            ("data/UnicodeData.txt", true),
            ("config.tex", true),
            ("absent.tex", false)
        ]
    );
}
