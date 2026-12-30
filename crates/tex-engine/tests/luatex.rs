#![cfg(feature = "luatex")]
//! Small INITEX jobs. Expected expansions checked with LuaTeX 1.17.

use std::path::Path;
use tex_engine::{Config, Engine, FileKind, Host, HostFile, Program};

struct Files(String);
impl Host for Files {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        let data = match kind {
            FileKind::Tfm => std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../tex-fonts/assets/classic/tfm")
                    .join(match name {
                        "demo.v1.tfm" => "cmr10.tfm",
                        other => other,
                    }),
            )
            .ok()?,
            _ => self.0.as_bytes().to_vec(),
        };
        Some(HostFile {
            path: name.into(),
            data: data.into(),
        })
    }
}

fn run(body: &str) -> Box<Engine> {
    let config = Config {
        program: Program::LuaTex,
        ..Config::default()
    };
    let input = format!("\\catcode123=1 \\catcode125=2\n{body}\n");
    let mut engine = Engine::initex(config, Some(Box::new(Files(input))));
    engine.run("check");
    engine
}

fn log(engine: &Engine) -> String {
    let text = String::from_utf8_lossy(&engine.log_file);
    assert_eq!(engine.history, 0, "{text}");
    text.replace('\n', "")
}

#[test]
fn lua_expands_before_execution_and_prints_with_current_catcodes() {
    let e = run(r#"
\def\factor{6}\count0=7
\directlua{x=\factor*\the\count0}
\edef\answer{\directlua{tex.sprint(x)}}
\message{[\the\luatexversion.\luatexrevision:\answer]}
\catcode33=0
\directlua{tex.sprint(string.char(33),"count1=13",string.char(33),"relax")}
\message{[\the\count1]}
\message{[\directlua{tex.sprint("a","b",3)}]}
\message{[\directlua{tex.print("a","b")}]}
\message{[\luaescapestring{hi "here" 'a'}]}
\directlua{texio.write_nl("term and log","job="..tex.jobname)}
\end"#);
    let s = log(&e);
    for expected in [
        "[117.0:42]",
        "[13]",
        "[ab3]",
        "[a b]",
        r#"[hi \"here\" \'a\']"#,
        "job=check",
    ] {
        assert!(s.contains(expected), "{expected}: {s}");
    }
}

#[test]
fn a_dump_restores_the_profile_but_not_lua_globals() {
    let ini = run(r"\def\answer{42}\directlua{x=11}\dump");
    log(&ini);
    let source = String::from(
        r#"\message{[\answer/\directlua{assert(not status.ini_version) tex.sprint(tostring(x))}]}\end"#,
    );
    let mut restored = Engine::from_format(
        Config::default(),
        Some(Box::new(Files(source))),
        &ini.outputs["check.fmt"],
    )
    .unwrap();
    assert_eq!(restored.config.program, Program::LuaTex);
    restored.run("fromfmt");
    let s = log(&restored);
    assert!(s.contains("[42/nil]"), "{s}");
}

#[test]
fn errors_do_not_publish_text_or_partial_lua_state() {
    let e = run(r#"
\directlua{x=17}
\directlua{x=12; tex.sprint("!"); error("failure")}
\message{[\directlua{tex.sprint(x)}]}
\directlua{while true do end}
\end"#);
    let s = String::from_utf8_lossy(&e.log_file);
    assert!(
        e.history > 0
            && s.contains("failure")
            && s.contains("[17]")
            && s.contains("instruction limit"),
        "{s}"
    );
}

#[test]
fn reads_and_writes_local_global_and_high_registers() {
    let e = run(r#"
\count32767=3 \dimen2=1pt
{\directlua{tex.count[32767]=tex.getcount(32767)*7
  tex.setdimen(2,tex.dimen[2]*3)
  tex.setcount("global",1,tex.count[32767]+2)}
\message{[\the\count32767,\the\dimen2]}}
\message{[\the\count32767,\the\dimen2,\the\count1]}
\end"#);
    let s = log(&e);
    assert!(
        s.contains("[21,3.0pt]") && s.contains("[3,1.0pt,23]"),
        "{s}"
    );
}

#[test]
fn invalid_register_assignment_aborts_the_chunk() {
    let e = run(r"\count1=5 \directlua{tex.count[1]=7 tex.count[32768]=0}
\message{[\the\count1]}\end");
    let s = String::from_utf8_lossy(&e.log_file);
    assert!(
        e.history > 0 && s.contains("integer out of range") && s.contains("[5]"),
        "{s}"
    );
}

#[test]
fn written_nodes_join_the_current_tex_list() {
    let e = run(r#"\font\rm=cmr10 \rm
\setbox1=\hbox{A\directlua{
local k=node.new(node.id("kern")) k.kern=65536
local g=node.new("glyph") g.font=font.current() g.char=66
k.next=node.copy(g) node.free(g) node.write(k)
local p=node.new("penalty") p.penalty=123 node.write(p)
}\global\count1=\lastpenalty}
\setbox2=\hbox{\directlua{
local s=node.new("glue") s.width=131072 s.stretch=65536 node.write(s)
}}
\message{[\the\wd1,\the\wd2,\the\count1]}\end"#);
    let s = log(&e);
    assert!(s.contains("[15.58337pt,2.0pt,123]"), "{s}");
}

#[test]
fn node_queries_and_direct_iterators_keep_list_identity() {
    let e = run(r#"\directlua{
local d=node.direct
local kinds=node.types()
assert(kinds[0]=="hlist" and node.id("disc")==7 and node.type(29)=="glyph")
kinds[0]=false
assert(node.types()[0]=="hlist" and node.whatsits()[node.subtype("pdf_literal")]=="pdf_literal")
assert(node.subtypes("glyph")[2]=="ligature" and node.subtypes(1)[1]=="line")
assert(node.values("dir")[1]=="TRT" and node.values("glue")[2]=="fil")
assert(not pcall(d.new,"disc"))
local a,b,c=d.new("glyph"),node.new("kern"),d.new(29,1)
d.setchar(a,65) d.setfont(a,2) d.setchar(c,66)
d.setnext(a,b) d.setprev(b,a) d.setnext(b,c) d.setprev(c,b)
assert(d.todirect(d.tonode(c))==c and node.tail(a)==c and d.getprev(b)==a)
node.setproperty(b,{tag=7})
assert(d.get_properties_table()[b].tag==7 and node.getproperty(b)==d.getproperty(b))
local total=0
for n,id,sub in d.traverse(a) do
  assert(id==d.getid(n) and sub==d.getsubtype(n))
  total=total+1
end
assert(total==3)
for n,sub in d.traverse_id(13,a) do assert(n==b and sub==0) total=total+1 end
for n,char,font in d.traverse_char(a) do
  assert(char==d.getchar(n) and font==d.getfont(n))
  total=total+1
end
assert(total==6)
node.flush_list(a)
assert(not d.getproperty(b) and not d.is_direct(c))
texio.write_nl("iterators passed")
}\end"#);
    assert!(log(&e).contains("iterators passed"));
}

#[test]
fn callbacks_observe_page_and_job_boundaries() {
    let e = run(r#"\outputmode=1 \pagewidth=100pt \pageheight=100pt
\directlua{
 local seq=""
 callback.register("start_page_number",function() seq=seq.."A" end)
 callback.register("finish_pdfpage",function(page) if page then seq=seq.."B" end end)
 callback.register("stop_page_number",function() seq=seq.."C" end)
 callback.register("stop_run",function() texio.write_nl("sequence:"..seq) end)
}
\shipout\hbox{}
\directlua{callback.register("stop_page_number",nil)}
\shipout\hbox{}
\end"#);
    let s = log(&e);
    assert!(s.contains("sequence:ABCAB"), "{s}");
}

#[test]
fn named_chunks_functions_and_output_streams() {
    let e = run(r#"
\directlua name {init} {lua.get_functions_table()[27]=function(n) tex.sprint("F("..n..")") end}
\directlua 12 {texio.write_nl("term","TERMONLY"); texio.write_nl("log","LOGONLY");texio.write_nl("안녕λ")}
\message{[call:\luafunction27]}
\message{[print:\directlua{tex.print({"a","b"})}]}
\message{[mix:\directlua{tex.print("a");tex.print("b");tex.sprint("c");tex.print("d");tex.sprint("e")}]}
\message{[유니코드:\directlua{tex.sprint("안녕λ")}]}
\catcode33=0
\message{[literal:\directlua{tex.sprint(-2,string.char(33),"relax"); tex.sprint("x")}]}
\end"#);
    let s = log(&e);
    for expected in [
        "[call:F(27)]",
        "[print:a b]",
        "[mix:a b cd e]",
        "[유니코드:안녕λ]",
        "[literal:!relaxx]",
        "LOGONLY안녕λ",
    ] {
        assert!(s.contains(expected), "{expected}: {s}");
    }
    let term = String::from_utf8_lossy(&e.term_out);
    assert!(
        !s.contains("TERMONLY") && term.contains("TERMONLY") && !term.contains("LOGONLY"),
        "{s} / {term}"
    );
}

#[test]
fn primitive_aliases_use_the_lua_profile_and_leave_definitions_alone() {
    let e = run(r#"
\def\xxrelax{mine}
\directlua{tex.enableprimitives("xx",{"directlua","pdfoutput","count","relax"})}
\message{[\meaning\xxdirectlua,\meaning\xxpdfoutput,\meaning\xxcount,\xxrelax]}
\xxdirectlua{tex.enableprimitives("alias",tex.extraprimitives())}
\message{[\aliasdirectlua{tex.sprint(25)}]}
\end"#);
    let s = log(&e);
    assert!(
        s.contains(r"[\directlua,undefined,\count,mine]") && s.contains("[25]"),
        "{s}"
    );
}

#[test]
fn pdf_variables_remain_assignable_after_expansion() {
    let e = run(r#"
\edef\leftedge{\pdfvariable horigin}
\message{[defaults=\the\leftedge,\the\pdfvariable majorversion.\the\pdfvariable minorversion,\the\pdfvariable compresslevel]}
\leftedge=10pt
{\pdfvariable horigin=6pt \message{[in=\the\leftedge]}}
\pdfvariable pageattr={rotate}
\message{[out=\the\pdfvariable horigin,\the\pdfvariable pageattr]}
\end"#);
    let s = log(&e);
    for expected in [
        "[defaults=0.0pt,1.0,0]",
        "[in=6.0pt]",
        "[out=10.0pt,rotate]",
    ] {
        assert!(s.contains(expected), "{s}");
    }
}

#[test]
fn unicode_input_does_not_imply_xdv() {
    let e = run(r#"
\outputmode=0 \font\rm=cmr10 \rm
\shipout\hbox{Hello \directlua{tex.sprint(42)}}
\end"#);
    let s = log(&e);
    assert!(s.contains("check.dvi"), "{s}");
    let bytes = &e.ship.dvi;
    assert_eq!(&bytes[..2], &[247, 2]);
    assert!(bytes[15..].starts_with(b" LuaTeX output "));
    assert_eq!(bytes.iter().rev().find(|&&b| b != 223), Some(&2));
}

#[test]
fn late_lua_expands_for_each_shipped_copy_of_a_box() {
    for mode in [0, 1] {
        let e = run(&(format!(r"\outputmode={mode} ")
            + r#"
\pagewidth=200pt \pageheight=100pt
\directlua{n=0}
\count2=7
\setbox1=\hbox{\latelua{n=n+1 texio.write_nl("LATE "..n.." "..\the\count2)}}
\setbox2=\hbox{\latelua{error("unshipped")}}
\count2=13 \directlua{texio.write_nl("BEFORE "..n)}
\shipout\copy1
\count2=24 \shipout\box1
\directlua{texio.write_nl("AFTER "..n)}
\end"#));
        let s = log(&e);
        for marker in ["BEFORE 0", "LATE 1 13", "LATE 2 24", "AFTER 2"] {
            assert!(s.contains(marker), "{s}");
        }
    }
}

#[test]
fn luadef_obeys_groups_and_protected_expansion() {
    let e = run(r#"
\directlua{
 local f=lua.get_functions_table()
 f[7]=function(n) tex.sprint("F"..n) end
 f[9]=function(n) tex.sprint("Y"..n) end
 f[10]=function(n) tex.count[2]=n end
}
\luadef\test=7 \message{[A:\meaning\test; \test]}
{\luadef\test=9\message{[B:\test]}}\message{[C:\test]}
{\global\luadef\test=9}\message{[D:\test]}
\protected\luadef\p=7 \edef\q{\p}\message{[P:\meaning\p;Q:\meaning\q]}
\edef\a{\test}\message{[a:\meaning\a]}
\luafunctioncall10\relax\message{[count:\the\count2]}
\end"#);
    let s = log(&e);
    for expected in [
        r"[A:expandable luacall 7; F7]",
        "[B:Y9]",
        "[C:F7]",
        "[D:Y9]",
        r"[P:luacall 7;Q:macro:->\p ]",
        "[a:macro:->Y9]",
        "[count:10]",
    ] {
        assert!(s.contains(expected), "{expected}: {s}");
    }
}

#[test]
fn source_requests_are_recorded_but_invalid_names_never_reach_the_host() {
    struct Project;
    impl Host for Project {
        fn read(&mut self, name: &str, _: FileKind) -> Option<HostFile> {
            let text = match name {
                "check.tex" => {
                    r#"\catcode123=1 \catcode125=2
\directlua{
    assert(loadfile("../other.lua")==nil)
    assert(loadfile("/outside.lua")==nil)
    assert(kpse.find_file("missing.lua")==nil)
    assert(io.open("../secret.lua")==nil and io.open("foo.lua","w")==nil)
    assert(io.open("first.exe")==nil and lfs.attributes("/outside.lua")==nil)
    assert(io.popen==nil and os.execute==nil)
    assert(lfs.attributes("info.lua","size")==11)
    local info=assert(io.open("data.lua","rb"))
    assert(info:read()=="--hi" and info:read("*a")=="return 7")
    assert(info:close() and not pcall(info.read,info))
    local stem="first"
    assert(loadfile(stem..".lua","b")==nil)
    assert(loadfile(stem..".lua","t",false)==nil)
    local custom=assert(loadfile(stem..".lua","t",{n=12}))
    assert(custom()==12)
    local f=assert(loadfile(stem..".lua"))
    assert(f()==dofile("./second.lua"))
    package.preload.example=function() return 6 end
    texio.write_nl("ANSWER "..(f()*require("example")))
}
\end"#
                }
                "missing.lua" => return None,
                "info.lua" => "-- just lua",
                "data.lua" => "--hi\nreturn 7",
                "first.lua" => "#!lua\nreturn n or 7",
                "second.lua" => "return 7",
                _ => panic!("unexpected input {name}"),
            };
            Some(HostFile {
                path: name.into(),
                data: text.as_bytes().into(),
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
    assert!(log(&engine).contains("ANSWER 42"));
    let reads: Vec<_> = engine
        .reads
        .iter()
        .map(|r| (r.name.as_str(), r.data.is_some()))
        .collect();
    assert_eq!(
        reads,
        [
            ("check.tex", true),
            ("missing.lua", false),
            ("info.lua", true),
            ("data.lua", true),
            ("first.lua", true), // scoped loadfile
            ("first.lua", true), // default environment
            ("second.lua", true)
        ]
    );
}

#[test]
fn init_status_and_text_output_are_available_to_modules() {
    let e = run(r#"
\catcode37=12
\directlua{
  assert(status.ini_version and status.luatex_engine=="luatex")
  assert(tex.luatexversion==117 and tex.inputlineno>0)
  assert(_G.tex==tex and status.shell_escape==0)
  texio.write_nl(("hello %s %d %%"):format("world",42))
}
\message{[literal:\directlua{tex.write(string.char(92).."relax abc")}]}
\end"#);
    let text = log(&e);
    assert!(
        text.contains("hello world 42 %") && text.contains(r"[literal:\relax abc]"),
        "{text}"
    );
}

#[test]
fn token_queries_observe_the_current_group_without_defining_unknown_names() {
    let e = run(r#"
\luadef\slot=8 \protected\luadef\prot=9
\countdef\firstcount=131 \attributedef\attr=8 \dimendef\firstdim=222
\directlua{
    local c=token.create("firstcount")
    assert(c.cmdname=="assign_int" and c.command==88 and c.index==131)
    assert(c.csname=="firstcount" and c.mode==333589)
    assert(token.create("slot").command==137 and token.create("prot").command==68)
    for i=1,40 do _G["global"..i]=i end
    assert(token.create("attr").index==8 and token.create("firstdim").index==222)
    assert(not token.is_defined("notyet"))
    local found=false
    for _,name in ipairs(tex.hashtokens()) do
        assert(not (name=="notyet"))
        if name=="firstcount" then found=true end
    end
    assert(found)
}
\savecatcodetable6
{\catcodetable6 \catcode64=11 \def\notyet{a}
\directlua{
    assert(tex.catcodetable==6 and tex.getcatcode(64)==11 and tex.getcatcode(0,64)==12)
    assert(token.is_defined("notyet") and token.create("notyet").cmdname=="call")
}}
\directlua{assert(tex.getcatcode(64)==12 and not token.is_defined("notyet"))}
\end"#);
    log(&e);
}

#[test]
fn ordinary_kern_and_penalty_lists_survive_math_conversion() {
    let e = run(r#"
\directlua{
    local k=node.new("kern")
    k.kern=65536
    local p=node.new("penalty")
    p.penalty=123
    k.next=p
    local copy=node.copy_list(k)
    local q=node.mlist_to_hlist(k,"text",false)
    assert(q==k and q.id==13 and q.kern==65536 and q.next.penalty==123)
    node.flush_list(q)
    assert(copy.kern==65536 and copy.next.prev==copy and copy.next.penalty==123)
    node.flush_list(copy)
}
\end"#);
    log(&e);
}

#[test]
fn lua_definitions_and_catcode_changes_respect_groups_and_errors() {
    let e = run(r#"
\savecatcodetable3
{\directlua{
    lua.get_functions_table()[17]=function(n) tex.sprint(n) end
    token.set_lua("slot",17,"global","protected")
    token.set_char("letter",65)
    assert(token.is_defined("letter") and token.create("slot").command==68)
    tex.setcatcode(64,11)
    tex.setcatcode("global",3,33,11)
    assert(tex.getcatcode(64)==11 and tex.getcatcode(3,33)==11)
}
\message{[in:\number\letter/\the\catcode64]}}
\catcodetable3
\message{[out:\meaning\letter/\meaning\slot/\the\catcode64/\the\catcode33]}
\end"#);
    let s = log(&e);
    assert!(
        s.contains("[in:65/11]") && s.contains("[out:undefined/luacall 17/12/11]"),
        "{s}"
    );
    let e = run(r#"
\directlua{token.set_char("letter",65,"global") tex.setcatcode("global",64,11) error("cancel")}
\message{[after:\meaning\letter/\the\catcode64]}
\end"#);
    let s = String::from_utf8_lossy(&e.log_file).replace('\n', "");
    assert!(e.history > 0 && s.contains("[after:undefined/12]"), "{s}");
}

#[test]
fn pre_dump_writes_named_registers_before_serialization() {
    let ini = run(r#"
\countdef\total=17 \dimendef\amount=19
\total=6 \amount=1pt
\directlua{
    assert(not pcall(tex.getcount,"amount"))
    assert(not pcall(tex.getdimen,"total"))
    assert(not pcall(tex.getcount,"missing"))
    callback.register("pre_dump", function()
        tex.setcount("global","total",tex.count.total*7)
        tex.dimen.amount=tex.getdimen("amount")+65536
    end)
}
\dump"#);
    log(&ini);
    let source = String::from(
        r#"\message{[\the\total,\the\amount]}\directlua{assert(not callback.find("pre_dump"))}\end"#,
    );
    let mut restored = Engine::from_format(
        Config::default(),
        Some(Box::new(Files(source))),
        &ini.outputs["check.fmt"],
    )
    .unwrap();
    restored.run("fromfmt");
    let s = log(&restored);
    assert!(s.contains("[42,2.0pt]"), "{s}");
    let e = run(
        r#"\directlua{callback.register("pre_dump",function() error("only on dump") end)}\end"#,
    );
    log(&e);
}

#[test]
fn lua_slots_consume_expanded_arguments_and_preserve_outer_edefs() {
    let e = run(r#"
\def\word{Hello}\def\n{7}
\directlua{
  lua.get_functions_table()[18]=function()
    assert(not token.scan_keyword("length"))
    assert(token.scan_keyword("label"))
    local s=token.scan_string()
    local n=token.scan_int()
    tex.sprint(s..n)
  end
}
\luadef\arguments=18
\edef\answer{X\arguments LaBeL{\word}-\n Y}
\message{[\answer]}
\message{[\directlua{tex.sprint(token.scan_string())}Plain rest]}
\end"#);
    let s = log(&e);
    assert!(
        s.contains("[XHello-7Y]") && s.contains("[Plain rest]"),
        "{s}"
    );
}

#[test]
fn character_tokens_and_local_let_bindings() {
    let e = run(r#"
\chardef\marker=63
{\directlua{
    assert(token.command_id("undefined_cs")==133)
    assert(token.create(65).cmdname=="letter")
    local name=token.create("marker")
    tex.runtoks(function()
        token.put_next(token.create("let"),name,token.create("missing"))
    end)
    assert(not token.is_defined("marker"))
    assert(node.subtype("late_lua")==8)
    local n=node.direct.new("kern")
    node.direct.setfield(n,"kern",65536)
    assert(node.direct.getfield(n,"kern")==65536)
    node.direct.free(n)
    local seq={2,3}
    table.insert(seq,1,1)
    assert(table.remove(seq,2)==2 and seq[2]==3)
    table.insert(package.searchers,1,function(n)
        if n=="custom" then return function() return 6 end end
    end)
    assert(require("custom")==6)
}
\ifx\marker\missing\message{[gone]}\fi}
\message{[\number\marker]}
\message{[\directlua{token.put_next(token.new(45,12),token.create(49))}]}
\end"#);
    let s = log(&e);
    assert!(
        s.contains("[gone]") && s.contains("[63]") && s.contains("[-1]"),
        "{s}"
    );
}

#[test]
fn lua_parsing_expressions_backtrack_and_substitute_byte_captures() {
    let e = run(r#"
\directlua{
    local p=require("lpeg")
    local sign=p.S("+-")
    local zone=p.Cs(sign*2*p.Cc(":")*2*p.P(-1))
    assert(zone:match("+0100")=="+01:00")
    assert(zone:match("-0830")=="-08:30")
    assert(zone:match("Z")==nil)
    assert(zone:match("+01000")==nil)
    local a,b=p.match((p.C("a")*"x"+p.C("ab"))*p.C(p.S("cd")^1),"abcd")
    assert(a=="ab" and b=="cd")
    local drop=p.Cg(p.P("a")*p.Cc("b"))
    assert(p.Cs((drop+p.P(1))^0):match("back")=="bbck")
    assert(not pcall(p.match,p.P("")^0,"stop"))
    assert(token.commands()[109]=="set_font" and token.command_id("xmath_given")==84)
    lua.setbytecode(3,function(i) tex.count[10]=i end)
    assert(lua.getbytecode(3)==lua.bytecode[3] and lua.getbytecode(0)==nil)
    lua.bytecode[3](3)
    assert(os.clock()<os.clock())
}
\message{[slot \the\count10]}\end"#);
    assert!(log(&e).contains("[slot 3]"));
}

#[test]
fn expanded_and_raw_token_reads_preserve_names_and_category_codes() {
    let e = run(r#"
\def\test{a}\countdef\i=13
\directlua{
    local m=token.get_next()
    local a=token.scan_token()
    local i=token.scan_token()
    local z=token.get_next()
    assert(m.csname=="test" and m.cmdname=="call")
    assert(a.command==11 and a.mode==97 and a.csname==nil)
    assert(i.csname=="i" and i.index==13 and i.cmdname=="assign_int")
    assert(z.command==11 and z.mode==90)
}\test\test\i Z
\end"#);
    log(&e);
}

#[test]
fn pdf_extension_dispatches_immediate_objects_and_page_literals() {
    let e = run(r#"
\outputmode=1
\pdfvariable compresslevel=0
\pdfvariable objcompresslevel=0
\immediate\pdfextension obj {<414243>}
\pdfextension info {/Title (Lua PDF)}
\shipout\hbox{\pdfextension literal direct {0.75 g}\vrule}
\end"#);
    log(&e);
    let pdf = String::from_utf8_lossy(&e.outputs["check.pdf"]);
    for value in ["<414243>", "/Title (Lua PDF)", "0.75 g"] {
        assert!(pdf.contains(value), "{value}");
    }
}

#[test]
fn lua_token_lists_keep_catcodes_and_prepend_each_batch_after_printed_text() {
    let e = run(r#"
\def\X{X}
\catcode65=0
\message{[\directlua{
 local a,b,c=token.new(65,12),token.new(66,12),token.new(67,12)
 token.put_next(a,b)
 token.put_next(c)
 tex.sprint("D")
 token.put_next(token.create("X"))
}]}
\message{[\directlua{token.put_next({token.new(65,12),token.new(66,12)})}]}
\end"#);
    let s = log(&e);
    assert!(s.contains("[DXCAB]") && s.contains("[AB]"), "{s}");
}

#[test]
fn tokens_compare_by_identity_or_character_and_category() {
    let e = run(r#"
\def\first{one}\let\second\first
\directlua{
    assert(token.create("first")==token.get_next())
    assert(token.create("first")~=token.create("second"))
    assert(token.new(65,11)==token.create(65))
    local call=token.new(23,68)
    assert(call.cmdname=="lua_call" and call.index==23 and call.csname==nil)
    assert(token.new(23,88).index==nil and token.new(333471,88).index==13)
    assert(token.new(65,12)~=token.create(65))
}\first
\end"#);
    log(&e);
}

#[test]
fn bare_ini_enables_its_own_extensions_and_preserves_last_named_cs() {
    let source = r#"\catcode123=1 \catcode125=2
\directlua{
    assert(not token.is_defined("outputmode") and not token.is_defined("ifcsname"))
    tex.enableprimitives("",{"ifcsname","lastnamedcs","pdfvariable","outputmode"})
}
\def\first{yes}\def\second{ok}
\message{[\csname first\endcsname/\lastnamedcs]}
\ifcsname second\endcsname\message{[\expandafter\string\lastnamedcs]}\fi
\outputmode=1 \pdfvariable minorversion=5
\message{[\the\outputmode/\the\pdfvariable minorversion]}
\end"#;
    let config = Config {
        program: Program::LuaTex,
        lua_bare: true,
        ..Config::default()
    };
    let mut e = Engine::initex(config, Some(Box::new(Files(source.into()))));
    e.run("bare");
    let s = log(&e);
    assert!(
        s.contains("[yes/yes]") && s.contains(r"[\second]") && s.contains("[1/5]"),
        "{s}"
    );
}

#[test]
fn scanners_can_consume_tokens_pushed_by_the_current_lua_function() {
    let e = run(r#"
\catcode35=6 \def\drop#1{}
\edef\result{\directlua{
    token.put_next(token.create("drop"))
    token.put_next({token.create("expandafter"),token.create("relax")})
    assert(token.scan_token().csname=="relax")
    token.put_next(token.new(55,12))
    token.put_next(token.new(51,12))
    local value=token.scan_int()
    tex.sprint(value)
}{ignored}X}
\message{[\result]}
\end"#);
    let s = log(&e);
    assert!(s.contains("[37X]"), "{s}");
}

#[test]
fn format_slots_reload_text_in_a_fresh_vm_and_discard_cleared_entries() {
    let e = run(r#"
\directlua{
    assert(not load("return ("))
    assert(not load(string.char(27).."Lua"))
    assert(not load("return 42",nil,"b"))
    lua.bytecode[20]=function() return 9 end
    lua.bytecode[20]=nil
    transient=123
    callback.register("pre_dump",function()
        local data=assert(load("return {value=42,old=transient}"))
        lua.setbytecode(7,data)
    end)
}
\dump"#);
    log(&e);
    let input = r#"\message{[\directlua{
        load=nil
        local f=assert(lua.getbytecode(7))
        assert(lua.bytecode[7]==f and not lua.bytecode[20])
        local data=f()
        assert(data.old==nil)
        tex.sprint(data.value)
        lua.bytecode[7]=nil
        assert(lua.getbytecode(7)==nil)
    }]}\end"#;
    for _ in 0..2 {
        let mut restored = Engine::from_format(
            Config::default(),
            Some(Box::new(Files(input.into()))),
            &e.outputs["check.fmt"],
        )
        .unwrap();
        restored.run("restored");
        assert!(log(&restored).contains("[42]"));
    }
}

#[test]
fn an_unsupported_captured_closure_does_not_produce_a_partial_format() {
    let e = run(r#"\directlua{local n=9 lua.bytecode[9]=function() return n end}\dump"#);
    assert!(e.history >= 2);
    assert!(!e.outputs.contains_key("check.fmt"));
}

#[test]
fn a_failed_pre_dump_does_not_write_a_format_in_nonstop_mode() {
    let e = run(r#"\nonstopmode\directlua{
        callback.register("pre_dump",function() error("incomplete") end)
    }\dump"#);
    assert!(e.history >= 2);
    assert!(!e.outputs.contains_key("check.fmt"));
}

#[test]
fn quoted_byte_strings_round_trip_through_the_lua_lexer() {
    let e = run(r#"\directlua{
        local v=string.char(34,92,10,0,54,13,9,127,49,195,169)
        local fmt=string.char(37).."q"
        local quoted=string.format(fmt,v)
        local f=assert(load("return "..quoted))
        assert(f()==v)
        assert(string.format(fmt,false)=="false")
        assert(string.format(fmt,23)=="23")
    }\end"#);
    log(&e);
}

#[test]
fn process_jobname_and_input_level_callbacks_return_strings() {
    let e = run(r#"
\directlua{
  callback.register("process_jobname",function(name) return name.." job" end)
  callback.register("input_level_string",function(level) return "TRACE"..tostring(level) end)
  texio.write_nl("Lua name "..tex.jobname)
}
\message{TeX name [\jobname]}
\def\test{123}
\tracingonline=1 \tracingmacros=1 \message{test \test}
\directlua{callback.register("process_jobname",nil)}
\message{Original [\jobname]}
\end"#);
    let s = log(&e);
    for marker in [
        "Lua name check job",
        "TeX name [check job]",
        r"TRACE1\test",
        "Original [check]",
    ] {
        assert!(s.contains(marker), "{s}");
    }
}

#[test]
fn protected_calls_return_values_and_pdf_dates_use_the_job_clock() {
    let e = run(r#"\directlua{
        local ok,v,w=xpcall(function(n) return n,n+1 end,tostring,41)
        assert(ok and v==41 and w==42)
        local ok,err=xpcall(function() error("problem") end,function(s) return "handled" end)
        assert(not ok and err=="handled")
        assert(pdf.getcreationdate()=="D:19700101000000Z")
    }\end"#);
    log(&e);
}

#[test]
fn install_parameterless_macros_and_transform_lpeg_captures() {
    let e = run(r#"
\def\test{old}
{\directlua{
    local p=require("lpeg")
    local d=p.R("09")
    local h=p.R("09","af","AF")
    local convert=(p.C(d^1)*":"*p.C(h^1))/function(a,b) return b,a end
    local a,b=convert:match("12:Ab2")
    assert(a=="Ab2" and b=="12")
    assert(not pcall(p.R,"abc"))
    local result=(h^1/function(s) return s.."!" end):match("Aa9")
    assert(result=="Aa9!")
    token.set_macro("test",result)
    token.set_macro(0,"answer","42","global")
    token.set_macro("empty","")
}
\message{[\test:\answer:\empty]}}
\message{[\test:\answer]}\end"#);
    let s = log(&e);
    assert!(s.contains("[Aa9!:42:]") && s.contains("[old:42]"), "{s}");
}

#[test]
fn numeric_token_creation_honors_explicit_char_given_commands() {
    let e = run(r#"
\count1=\directlua{
  local t=token.create(37,82)
  assert(t.cmdname=="char_given" and t.mode==37)
  token.put_next(t)
  local u=token.get_next()
  assert(u==t)
  token.put_next(u)
}\relax
\message{[number \the\count1]}\end"#);
    assert!(log(&e).contains("[number 37]"));
}

#[test]
fn registered_slots_resume_expanded_scans_in_the_same_lua_state() {
    let e = run(r#"
\directlua{
  local functions=lua.get_functions_table()
  local calls=0
  functions[21]=function()
    calls=calls+1
    local value=token.scan_string()
    tex.sprint("["..value..":"..tostring(calls).."]")
  end
  functions[22]=function()
    calls=calls+1
    token.put_next(token.create(88,11))
  end
}
\luadef\outerfn=21 \luadef\innerfn=22
\edef\answer{\outerfn{A\outerfn{B\innerfn C}D}}
\message{[\answer]}\end"#);
    let s = log(&e);
    assert!(s.contains("[[A[BXC:3]D:3]]"), "{s}");
}

#[test]
fn failed_nested_slot_ends_the_scan_instead_of_waiting_for_more_input() {
    let e = run(r#"
\directlua{
    local f=lua.get_functions_table()
    f[3]=function() tex.sprint(token.scan_string()) end
    f[4]=function() error("failed inner scan") end
}
\luadef\scanouter=3 \luadef\scaninner=4
\message{\scanouter{X\scaninner Y}}\end"#);
    assert!(e.history >= 2);
    let s = String::from_utf8_lossy(&e.log_file);
    assert!(s.contains("failed inner scan"), "{s}");
}

#[test]
fn lua_parsing_expression_grammar_and_replacements() {
    let e = run(r#"
\directlua{
    local p=require("lpeg")
    local digit=p.R("09")
    local word=p.C((p.P(1)-":")^1)
    local number=p.C(digit^1)
    local key=word*":"*number
    local t=p.Ct(key*p.Cp()):match("aa:12b")
    assert(t[1]=="aa" and t[2]=="12" and t[3]==6)
    assert((key/2):match("aa:12")=="12")
    assert((key/0):match("aa:12")==6)
    assert((number/{["12"]=42}):match("12")==42)
    local pct=string.char(37)
    assert((key/(pct.."2-"..pct.."1")):match("aa:12")=="12-aa")
    local rec=p.P{"s",s=p.P("(")*p.V("s")*")"+digit}
    assert(type(rec)=="userdata" and type({})=="table")
    assert(p.type(rec)=="pattern" and (rec * -p.P(1)):match("((4))")==6)
    assert(not (rec * -p.P(1)):match("((4))!"))
    local f=p.Cmt(number,function(s,i,n)
        return n=="12",i,n
    end)
    local group=p.Cg(word,"name")
    local cap=p.Ct(group*":"*number*p.Cb("name")):match("ab:42")
    assert(cap.name=="ab" and cap[1]=="42" and cap[2]=="ab")
    assert(group:match("ab")==3)
    assert(not pcall(p.match,p.Cb("missing"),""))
    local sum=p.Cf(p.Carg(1)*p.Cg(p.C(digit)*p.C(digit))^1,
        function(n,x,y) return n+tonumber(x..y) end)
    assert(sum:match("1234",1,10)==56)
    assert(not pcall(p.match,sum,"12"))
    local pos,value=f:match("12")
    assert(pos==3 and value=="12" and not f:match("23"))
    assert(not pcall(p.match,p.P{p.V(1)},""))
}
\message{[grammar ok]}\end"#);
    assert!(log(&e).contains("[grammar ok]"));
}

#[test]
fn lua_package_helpers_are_deterministic_and_local_to_one_job() {
    for _ in 0..2 {
        let e = run(r#"
\directlua{
    assert(os.getenv("HOME")==nil and os.getenv("PATH")==".")
    assert(os.execute==nil and io.popen==nil)
    os.setenv("HOME","job")
    assert(os.getenv("HOME")=="job" and os.env.HOME=="job")
    assert(kpse.expand_var("$HOME/${HOME}/$ABSENT")=="job/job/$ABSENT")
    assert(io.stdout:setvbuf("no") and io.output()==io.stdout and io.stderr:flush())
    assert(os.difftime(7,4)==3 and io.read()==nil)
    math.randomseed(17)
    local r=math.random()
    assert(r>0 and r<1 and math.random(1)==1)
    math.randomseed(17)
    assert(r==math.random())
    local a={4,1,3,2,5}
    table.sort(a)
    assert(table.concat(a)=="12345")
    table.sort(a,function(x,y) return x>y end)
    table.move(a,1,3,2)
    assert(table.concat(a)=="55431")
    local b=table.move(a,2,4,1,{})
    assert(table.concat(b)=="543")
    print("helpers ok")
}
\message{[finished]}\end"#);
        assert!(log(&e).contains("[finished]"));
    }
}

#[test]
fn load_rebinds_an_environment_without_running_the_parsed_chunk() {
    let e = run(r#"
\directlua{
    local env={base=6,word="ok"}
    local src="answer=base*7 return answer,word:upper(),..."
    local f=assert(load(src))
    local image=string.dump(f,true)
    assert(not load(image,nil,"t"))
    assert(not load(image.."x",nil,"b"))
    assert(not pcall(string.dump,math.floor))
    local g=assert(load(image,"example","b",env))
    assert(not env.answer)
    local n,s,more=g("extra")
    assert(n==42 and env.answer==42 and s=="OK" and more=="extra")
    assert(not answer)
    local h=assert(load("return tostring,base",nil,nil,env))
    local hidden,v=h()
    assert(hidden==nil and v==6)
    assert(not load("end touched=true",nil,nil,env) and not touched)
    local block="do local i=counter counter=i+1 f=function() return i end end "
    local many=assert(load(string.rep(block,300).."return f()",nil,nil,env))
    env.counter=0
    assert(many()==299 and env.counter==300 and not counter)
}
\message{[scoped]}\end"#);
    assert!(log(&e).contains("[scoped]"));
}

#[test]
fn define_font_can_select_an_existing_design_and_release_the_hook() {
    let e = run(r#"\font\base=cmr10\relax
\directlua{
    local base=font.id("base")
    callback.register("define_font",function(name,size,id)
        assert(name=="alias-2.ttf" and size==786432 and id==base+1,name.." "..size.." "..id.." "..base)
        return base
    end)
    callback.register("glyph_stream_provider",function() return "data" end)
    assert(callback.find("glyph_stream_provider")()=="data")
}
\font\other=alias-2.ttf at 12pt\relax
\directlua{
    assert(font.id("other")==font.id("base"))
    callback.register("define_font",false)
    callback.register("glyph_stream_provider",nil)
    assert(not callback.find("define_font"))
}
\font\last=cmr10 at 12pt\relax
\directlua{assert(font.id("last")>font.id("base"))}\end"#);
    log(&e);
}

#[test]
fn hpack_filter_commits_explicit_kerns_before_measuring_the_box() {
    let e = run(r#"\font\rm=cmr10 \rm
\directlua{callback.register("hpack_filter",function(head,group,size,packing,dir)
    assert(group=="hbox" and size==0 and packing=="additional" and dir=="TLT")
    assert(head.id==29 and head.char==65 and head.font==font.current())
    local k=head.next
    assert(k.prev==head and k.id==13 and k.kern==65536 and k.subtype==1)
    assert(k.next.char==66 and node.tail(head).penalty==123)
    k.kern=196608
    tex.count[7]=43
    return head
end)}
\count7=12 {\global\setbox1=\hbox{A\kern1pt B\penalty123}
\message{[inner=\the\count7]}}
\message{[outer=\the\count7]}
\directlua{callback.register("hpack_filter",false)}
\setbox2=\hbox{A\kern1pt B\penalty123}
\message{[\the\wd1,\the\wd2]}\end"#);
    let s = log(&e);
    assert!(s.contains("[inner=43]") && s.contains("[outer=12]"), "{s}");
    assert!(s.contains("[17.58337pt,15.58337pt]"), "{s}");
}

#[test]
fn paragraph_filter_sees_glyphs_and_changes_a_break_penalty() {
    let e = run(r#"\font\rm=cmr10 \rm
\directlua{callback.register("pre_linebreak_filter",function(head,group)
    assert(group=="")
    local letters=""
    for g,c in node.traverse_char(head) do letters=letters..string.char(c) end
    assert(letters=="AB")
    for p in node.traverse_id(14,head) do
        if p.penalty==123 then p.penalty=-10000 texio.write_nl("break here") end
    end
    return head
end)}
\hsize=30pt \rightskip=0pt plus 1fil \parfillskip=0pt plus 1fil
\setbox0=\vbox{\noindent A\penalty123 B\par\global\count0=\prevgraf}
\message{[lines=\the\count0]}\end"#);
    let s = log(&e);
    assert!(s.contains("break here") && s.contains("[lines=2]"), "{s}");
}

#[test]
fn list_filter_rejects_unimplemented_edits() {
    let e = run(r#"\scrollmode\font\rm=cmr10 \rm
\directlua{callback.register("hpack_filter",function(head)
    head.next=nil return head
end)}
\setbox0=\hbox{AB}\end"#);
    let s = String::from_utf8_lossy(&e.log_file);
    assert!(
        e.history > 0 && s.contains("unsupported node relink"),
        "{s}"
    );
}

#[test]
fn tex_get_reads_primitive_parameters_with_local_scope() {
    let e = run(r#"
\hsize=12pt \language=3 \countdef\alias=0
\directlua{
    assert(tex.get("hsize")==786432 and tex.get("language")==3)
    assert(tex.get("alias")=="alias" and tex.get("unknown")=="unknown")
    assert(tex.get("font")==nil and tex.get("count")==nil)
    assert(tex.get("textdirection")==0 and tex.get("pardir")=="TLT")
    assert(tex.get("inputlineno")==tex.inputlineno and tex.get("catcodetable")==0)
}
{\hsize=-2sp \language=5 \let\hsize=\relax
\directlua{assert(tex.get("hsize")==-2 and tex.get("language")==5)}}
\directlua{assert(tex.get("hsize")==786432 and tex.get("language")==3)}
\end"#);
    log(&e);
}

#[test]
fn read_tfm_scales_detached_metrics_and_preserves_loaded_fonts() {
    let e = run(r#"
\font\demo=cmr10 at 10pt
\demo\relax
\directlua{
    local id=font.current()
    assert(id==1 and font.max()==id)
    local f=font.read_tfm("cmr10.tfm",786432)
    assert(f.name=="cmr10" and f.size==786432 and f.designsize==655360)
    assert(f.type=="unknown" and f.checksum==1274110073 and f.parameters.quad==786434)
    assert(f.characters[65].width==589825 and f.characters[65].height==537394)
    f.characters[65].width=0
    local g=font.read_tfm("cmr10",-1000)
    assert(g.size==655360 and g.characters[65].width==491521 and g.parameters.quad==655361)
    assert(font.read_tfm("cmr10",0).size==0)
    assert(not pcall(font.read_tfm,"cmr10"))
    assert(not pcall(font.read_tfm,"../cmr10",655360))
    assert(not pcall(font.read_tfm,"missing",655360))
    assert(font.current()==id and font.max()==id and font.getfont(id).characters[65].width==491521)
}
\font\other=cmr10 at 12pt
\directlua{assert(font.max()==2 and font.getfont(2).size==786432)}
\end"#);
    log(&e);
}

#[test]
fn define_font_installs_requested_metrics_and_rejects_changed_tables() {
    let e = run(r#"
\directlua{
    callback.register("define_font",function(name,size,id)
        assert(font.max()+1==id)
        return font.read_tfm(name,size)
    end)
}
\font\demo=cmr10 at 12pt \demo\relax
\directlua{
    local f=font.getfont(font.current())
    assert(font.max()==1 and f.size==786432 and f.characters[65].width==589825)
}
\setbox0=\hbox{A}\message{[width=\number\wd0]}
\end"#);
    assert!(log(&e).contains("[width=589825]"));
    for mutation in [
        "f.characters[65].width=0",
        "f.characters[65]=nil",
        "f.parameters.quad=1",
        "f.characters[65].commands={}",
        "f.characters[200]={}",
        "f.name='other'",
    ] {
        let e = run(&r#"\scrollmode
\directlua{callback.register("define_font",function(name,size,id)
    local f=font.read_tfm(name,size)
    MUTATE
    return f
end)}
\font\bad=cmr10 at 10pt\relax
\end"#
            .replace("MUTATE", mutation));
        assert_eq!(e.font_ptr, 0, "{mutation}");
        assert!(
            String::from_utf8_lossy(&e.log_file).contains("unsupported Lua font table"),
            "{mutation}"
        );
    }
}

#[test]
fn define_font_installs_the_same_dotted_design_it_validates() {
    let e = run(r#"
\directlua{
    callback.register("define_font",function(name,size)
        return font.read_tfm(name,size)
    end)
}
\font\first=demo.v1 at 12pt\relax
\font\second=demo.v1.tfm at 12pt\relax
\setbox0=\hbox{\first A\second A}
\message{[width=\number\wd0]}\end"#);
    assert!(log(&e).contains("[width=1179650]"));
}

#[test]
fn temporary_node_heads_and_direct_links_stay_in_lua() {
    let e = run(r#"
\directlua{
    local d=node.direct
    assert(d.free(nil)==nil and d.copy(nil)==nil and d.tail(nil)==nil)
    d.flush_node(nil)
    d.flush_list(nil)
    d.setproperty(nil,nil)
    assert(d.getproperty(nil)==nil)
    local p,q=d.getboth(nil)
    assert(p==nil and q==nil and d.getprev(nil)==nil and d.getnext(nil)==nil)
    assert(d.getid(nil)==nil and d.getsubtype(nil)==nil)
    assert(d.getchar(nil)==nil and d.getfont(nil)==nil)
    local c,id=d.is_char(nil)
    assert(c==nil and id==39)
    local g,id=d.is_glyph(nil)
    assert(g==false and id==39)
    local t=d.new("temp")
    assert(t.id==41 and d.getsubtype(t)==0 and d.tonode(t).subtype==nil)
    assert(not pcall(node.write,t))
    local a,b=d.new("glyph"),d.new("kern")
    assert(d.setlink(t,a,b)==t)
    local p,q=d.getboth(a)
    assert(p==t and q==b and d.getnext(t)==a and d.getprev(b)==a)
    d.setboth(a,nil,b)
    local p,q=d.getboth(a)
    assert(p==nil and q==b)
    assert(d.setlink(nil,a,nil)==a)
    local p,q=d.getboth(a)
    assert(p==nil and q==nil and d.getnext(t)==a)
    assert(d.setlink(t,a,nil)==t and d.free(t)==a and d.getprev(a)==t)
    d.setprev(a,nil)
    d.flush_node(a)
    d.flush_node(b)
}
\end"#);
    log(&e);
}

#[test]
fn glyph_queries_and_protection_follow_inclusive_ranges() {
    let e = run(r#"
\font\demo=cmr10 \demo\relax
\directlua{
    local d=node.direct
    local k=node.new("kern")
    local x=node.new("glyph",1)
    local y=node.new("glyph",2)
    x.char=65 x.font=font.current() y.char=66
    k.next=x x.next=y
    local h,j,t=d.todirect(k),d.todirect(x),d.todirect(y)
    local c,f=d.is_glyph(j)
    assert(c==65 and f==1 and d.uses_font(j,1) and not d.uses_font(h,1))
    assert(d.is_char(j)==65 and d.is_char(j,1)==65 and d.is_char(j,2)==false)
    local none,id=d.is_char(h)
    assert(none==nil and id==13 and d.has_glyph(h)==j)
    d.protect_glyphs(h,j)
    assert(x.subtype==256 and y.subtype==2 and d.is_char(j)==false)
    assert(d.is_glyph(j)==65 and d.is_char(t)==66)
    node.protect_glyphs(k)
    assert(x.subtype==512 and y.subtype==258)
    node.unprotect_glyphs(k)
    assert(x.subtype==256 and y.subtype==2)
    d.unprotect_glyph(j)
    assert(x.subtype==256)
    k.next=nil
    assert(d.has_glyph(h)==nil)
}
\end"#);
    log(&e);
}

#[test]
fn filter_glyph_protection_is_local_and_does_not_allow_other_subtype_edits() {
    let e = run(r#"\font\rm=cmr10 \rm
\directlua{callback.register("hpack_filter",function(head)
    assert(node.is_char(head)==65)
    node.direct.protect_glyphs(node.direct.todirect(head))
    assert(node.is_char(head)==false and node.is_glyph(head)==65)
    head.next.kern=0
    return head
end)}
\setbox0=\hbox{A\kern1pt B}
\message{[width=\the\wd0]}\end"#);
    assert!(log(&e).contains("[width=14.58337pt]"));
    for change in [
        "head.subtype=256",
        "node.protect_glyph(head) head.subtype=5",
        "head.subtype=4 node.protect_glyph(head)",
    ] {
        let e = run(&r#"\scrollmode\font\rm=cmr10 \rm
\directlua{callback.register("hpack_filter",function(head)
    CHANGE return head
end)}
\setbox0=\hbox{A}\end"#
            .replace("CHANGE", change));
        assert!(
            e.history > 0
                && String::from_utf8_lossy(&e.log_file).contains("unsupported change to subtype"),
            "{change}"
        );
    }
}
