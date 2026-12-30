//! The cache is private to a Lua job and does not produce TeX output files.
#![cfg(feature = "luatex")]

use tex_engine::{Config, Engine, FileKind, Host, HostFile, Program};

struct Files(String);

impl Host for Files {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        assert_eq!(kind, FileKind::Tex);
        let input = match name {
            "check.tex" => self.0.as_bytes(),
            "data.txt" => b"TeX input\n",
            _ => panic!("unexpected host read {name}"),
        };
        Some(HostFile {
            path: name.into(),
            data: input.into(),
        })
    }
}

fn check(body: &str) -> Box<Engine> {
    let config = Config {
        program: Program::LuaTex,
        ..Config::default()
    };
    let source = format!("\\catcode123=1 \\catcode125=2 \\scrollmode\n{body}\n\\end\n");
    let mut e = Engine::initex(config, Some(Box::new(Files(source))));
    e.run("check.tex");
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
    assert!(e.outputs.is_empty());
    e
}

#[test]
fn binary_files_and_directory_metadata_survive_between_invocations_only() {
    check(
        r#"
\directlua{
    local root=os.getenv("TEXMFCACHE")
    assert(root=="/texmf-cache" and os.env.TEXMFCACHE==root and lfs.isdir(root))
    local dir=root.."/fonts"
    assert(not lfs.mkdir(dir.."/names"))
    assert(lfs.mkdir(dir) and not lfs.mkdir(dir))
    assert(lfs.attributes(dir.."/","mode")=="directory" and not lfs.isfile(dir))
    path=dir.."/test.bin"
    local file=assert(io.open(dir.."//./test.bin","wb"))
    assert(file:write("one",string.char(10),"two",string.char(0),3)==file)
    assert(file:flush() and file:close() and not pcall(file.write,file,"x"))
    local attrs=lfs.attributes(path)
    assert(attrs.size==9 and attrs.mode=="file" and attrs.modification==os.time())
}
\directlua{
    local file=assert(io.open(path,"rb"))
    assert(file:read(0)=="" and file:read("*L")=="one"..string.char(10))
    assert(file:seek()==4 and file:read(3)=="two" and file:read("*a")==string.char(0).."3")
    assert(not file:read(1) and file:read("a")=="" and not file:write("y"))
    assert(file:seek("end",-1)==8 and file:read()=="3" and file:close())
    local lines=io.lines(path)
    assert(lines()=="one" and lines()=="two"..string.char(0).."3" and not lines())
    local names={}
    for n in lfs.dir("/texmf-cache/fonts") do names[n]=true end
    assert(names["."] and names[".."] and names["test.bin"])
}
"#,
    );
    check(r#"\directlua{assert(not lfs.isdir("/texmf-cache/fonts"))}"#);
}

#[test]
fn appends_seeks_truncation_and_atomic_rename_use_only_the_virtual_tree() {
    check(
        r#"
\directlua{
    local dir="/texmf-cache/names"
    local a,b=dir.."/temp",dir.."/final"
    assert(lfs.mkdir(dir))
    local f=assert(io.open(a,"w+b"))
    assert(f:write()==f and f:write("")==f)
    for i=1,1100 do assert(f:write("x")) end
    assert(f:seek()==1100 and f:seek("set",2)==2 and f:write("Z"))
    assert(f:seek("set",0)==0 and f:read(4)=="xxZx")
    assert(f:write("a",23,"b")==f and f:seek("set",4)==4 and f:read(4)=="a23b")
    assert(not pcall(f.write,f,"invalid",nil) and f:seek()==8)
    assert(f:seek("end",2)==1102 and f:write("a") and f:close())
    f=assert(io.open(a,"ab"))
    assert(f:seek("set",0)==0 and f:write("b") and f:close())
    assert(io.open(b,"w"):write("old"):close())
    assert(os.rename(a,b) and not lfs.isfile(a) and lfs.isfile(b))
    assert(lfs.attributes(b,"size")==1104)
    f=assert(io.open(b,"rb"))
    assert(f:seek("end",-4)==1100 and f:read("a")==string.char(0,0).."ab")
    assert(f:close() and not lfs.rmdir(dir))
    assert(io.open(b,"w"):close() and lfs.attributes(b,"size")==0)
    assert(os.remove(b) and lfs.rmdir(dir) and not lfs.isdir(dir))
}
"#,
    );
}

#[test]
fn cache_paths_cannot_escape_become_modules_or_modify_inputs() {
    let e = check(
        r#"
\directlua{
    local root=os.env.TEXMFCACHE
    assert(kpse.expand_path("$TEXMFCACHE")==root and kpse.expand_path("~")=="")
    assert(kpse.var_value("TEXMFCACHE")==root and not kpse.var_value("HOME"))
    assert(kpse.var_value("texmf_casefold_search")=="1")
    os.setenv("texmf_casefold_search","0")
    assert(kpse.var_value("texmf_casefold_search")=="0" and kpse.expand_var("$texmf_casefold_search")=="0")
    os.setenv("texmf_casefold_search",nil)
    assert(kpse.var_value("texmf_casefold_search")=="1")
    local cache=root.."/payload.lua"
    for _,p in ipairs({"data.txt","/texmf-cache2/x",root.."/../x",root.."/a/../../data.txt",
        root.."/a"..string.char(92).."x",root.."/x"..string.char(0)}) do
        assert(not io.open(p,"wb") and not lfs.mkdir(p) and not os.remove(p))
    end
    assert(not os.remove(root) and not io.open(root,"w"))
    assert(io.open(cache,"w"):write("return 7"):close())
    assert(kpse.readable_file(cache)==cache)
    assert(not loadfile(cache) and not pcall(dofile,cache))
    assert(not os.rename(cache,"data.txt") and not os.rename("data.txt",cache))
    assert(io.open("data.txt","r"):read()=="TeX input")
    assert(lfs.isfile("data.txt") and not lfs.isdir("data.txt"))
    assert(not io.popen and not os.execute)
}
"#,
    );
    let names = e.reads.iter().map(|r| r.name.as_str()).collect::<Vec<_>>();
    assert_eq!(names, ["check.tex", "data.txt"]);
}

#[test]
fn quotas_fail_before_mutation_and_release_space_on_remove() {
    check(
        r#"
\directlua{
    local a,b,c="/texmf-cache/a","/texmf-cache/b","/texmf-cache/c"
    local block=string.rep("x",1048576)
    local f=assert(io.open(a,"wb"))
    assert(f:write(block,block,block,block))
    assert(not f:write("x") and f:seek()==4194304 and lfs.attributes(a,"size")==4194304)
    assert(f:close())
    assert(io.open(b,"w"):write(block,block,block,block):close())
    local out=assert(io.open(c,"w"))
    assert(not out:write("x","y") and out:seek()==0)
    assert(os.remove(b) and out:write("ok") and out:close())
    assert(io.open(c):read("*a")=="ok")
}
\directlua{
    for i=1,254 do assert(lfs.mkdir("/texmf-cache/d"..i)) end
    assert(not io.open("/texmf-cache/extra","w"))
    assert(lfs.rmdir("/texmf-cache/d1") and io.open("/texmf-cache/extra","w"):close())
}
"#,
    );
}
