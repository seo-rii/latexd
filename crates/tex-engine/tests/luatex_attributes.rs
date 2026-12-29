#![cfg(feature = "luatex")]
//! Integer attributes checked with LuaTeX 1.17 INITEX.

use tex_engine::{Config, Engine, FileKind, Host, HostFile, Program};

struct Project(String);

impl Host for Project {
    fn read(&mut self, name: &str, _: FileKind) -> Option<HostFile> {
        Some(HostFile {
            path: name.into(),
            data: self.0.as_bytes().into(),
        })
    }
}

fn run(body: &str) -> Box<Engine> {
    let config = Config {
        program: Program::LuaTex,
        ..Config::default()
    };
    let input = format!("\\catcode123=1 \\catcode125=2\n{body}\n");
    let mut engine = Engine::initex(config, Some(Box::new(Project(input))));
    engine.run("check");
    engine
}

fn log(e: &Engine) -> String {
    let text = String::from_utf8_lossy(&e.log_file);
    assert_eq!(e.history, 0, "{text}");
    text.replace('\n', "")
}

#[test]
fn aliases_and_arithmetic_share_the_attribute_but_leave_counts_alone() {
    let e = run(r"
\count7=19
\attributedef\a=7
\message{[\meaning\a,\meaning\attribute,\meaning\attributedef]}
\message{[\the\a,\the\attribute65535]}
\attribute7=62 \advance\a by 7 \divide\attribute7 by 4 \multiply\a by 2
\message{[\the\a,\the\attribute7,\the\count7]}
\a=\numexpr\attribute7*2+1\relax
\message{[\the\a]}\end");
    let text = log(&e);
    for check in [
        r"[\attribute7,\attribute,\attributedef]",
        "[-2147483647,-2147483647]",
        "[34,34,19]",
        "[69]",
    ] {
        assert!(text.contains(check), "{check}: {text}");
    }
}

#[test]
fn groups_restore_values_and_aliases_unless_global() {
    let e = run(r"
\attributedef\a=32768 \a=-7
\begingroup
  \attributedef\a=65535 \a=11 \attribute32768=17
  \message{[\the\a,\the\attribute32768]}
  \begingroup \global\a=77 \endgroup
\endgroup
\message{[\the\a,\the\attribute65535]}
\begingroup \a=-2147483647 \message{[\the\a]} \endgroup
\message{[\the\a]}\end");
    let text = log(&e);
    assert!(text.contains("[11,17]"), "{text}");
    assert!(text.contains("[-7,77]"), "{text}");
    assert!(text.contains("[-2147483647]"), "{text}");
    assert!(text.contains("[-7]"), "{text}");
}

#[test]
fn invalid_numbers_report_and_fall_back_to_zero() {
    let e = run(r"
\attribute65535=9
\attribute65536=42 \message{[\the\attribute0]}
\attributedef\a=-1 \a=71 \message{[\the\attribute0,\the\attribute65535]}
\end");
    let text = String::from_utf8_lossy(&e.log_file).replace('\n', "");
    assert!(e.history > 0);
    assert_eq!(text.matches("Bad register code").count(), 2, "{text}");
    assert!(text.contains("[42]"), "{text}");
    assert!(text.contains("[71,9]"), "{text}");
}

#[test]
fn formats_keep_aliases_and_sparse_values() {
    let ini = run(r"\attribute0=12 \attributedef\last=65535 \last=-9 \dump");
    log(&ini);
    let body = String::from(r"\message{[\the\attribute0,\the\attribute1,\the\last]} \end");
    let mut restored = Engine::from_format(
        Config::default(),
        Some(Box::new(Project(body))),
        &ini.outputs["check.fmt"],
    )
    .unwrap();
    restored.run("after");
    let text = log(&restored);
    assert!(text.contains("[12,-2147483647,-9]"), "{text}");
}

#[test]
fn named_and_numeric_attribute_registers_share_pending_and_committed_values() {
    let e = run(r#"\scrollmode
\attributedef\first=0 \attributedef\last=65535
\count32767=7 \dimen32767=3pt \attribute32768=8
\directlua{
    assert(tex.attribute[0]==-2147483647 and tex.getattribute("last")==-2147483647)
    assert(tex.getattribute(32768)==8 and tex.attribute[32767]==-2147483647)
    tex.attribute["first"]=2147483647
    tex.setattribute("last",-2000000000)
    tex.attribute[32767]=12
    tex.setattribute(32768,19)
    assert(tex.getattribute(0)==2147483647 and tex.attribute[65535]==-2000000000)
    assert(tex.count[32767]==7 and tex.dimen[32767]==196608)
}
\message{[A:\the\first,\the\attribute32767,\the\attribute32768,\the\last]}
\attribute65535=99 \advance\first by -7
\directlua{
    assert(tex.attribute.last==99 and tex.getattribute("first")==2147483640)
    assert(tex.getattribute(32767)==12 and tex.attribute[32768]==19)
    assert(tex.count[32767]==7 and tex.dimen[32767]==196608)
}
\end"#);
    let log = String::from_utf8_lossy(&e.log_file).replace('\n', "");
    assert_eq!(e.history, 0, "{log}");
    assert!(log.contains("[A:2147483647,12,19,-2000000000]"), "{log}");
}

#[test]
fn local_clears_restore_outer_values_and_global_clears_survive_group_exit() {
    let e = run(r#"\scrollmode
\attributedef\A=65535 \attributedef\B=1
\A=35 \B=36
{\directlua{tex.attribute[65535]=-2147483647 tex.setattribute("B",-7)}
 \message{[local:\the\A,\the\B]}
 {\directlua{tex.setattribute("global",1,-2147483647) tex.attribute.A=41}}
 \directlua{assert(tex.attribute.A==-2147483647 and tex.attribute.B==-2147483647)}}
\directlua{assert(tex.getattribute("A")==35 and tex.getattribute(1)==-2147483647)}
{\globaldefs=-1 \directlua{tex.setattribute("global","A",42) tex.attribute.B=7}}
\directlua{assert(tex.attribute.A==42 and tex.attribute.B==-2147483647)}
{\globaldefs=1 \directlua{tex.attribute[65535]=43 tex.setattribute("B",0)}}
\message{[global:\the\A,\the\B]}
\end"#);
    let log = String::from_utf8_lossy(&e.log_file).replace('\n', "");
    assert_eq!(e.history, 0, "{log}");
    assert!(log.contains("[local:-2147483647,-7]"), "{log}");
    assert!(log.contains("[global:43,0]"), "{log}");
}

#[test]
fn invalid_indices_and_wrong_register_families_do_not_alias_storage() {
    let e = run(r#"\scrollmode
\attributedef\attr=8 \countdef\counter=8 \dimendef\length=8
\directlua{
    for _,key in ipairs({-1,65536,1.5,"counter","length","undefined"}) do
        assert(not pcall(tex.getattribute,key))
        assert(not pcall(tex.setattribute,key,1))
    end
    assert(not pcall(tex.getcount,"attr") and not pcall(tex.setdimen,"attr",5))
    assert(not pcall(tex.setattribute,8,nil) and not pcall(tex.setattribute,8,true))
    assert(not pcall(tex.setattribute,8,2147483648))
    assert(tex.attribute.attr==-2147483647)
}
\end"#);
    assert_eq!(e.history, 0, "{}", String::from_utf8_lossy(&e.log_file));
}

#[test]
fn a_failed_chunk_discards_pending_attribute_assignments() {
    let e = run(r#"\scrollmode
\attribute27=81
\directlua{tex.setattribute("global",27,93) tex.attribute[65536]=1}
\message{[saved:\the\attribute27]}
\end"#);
    let log = String::from_utf8_lossy(&e.log_file).replace('\n', "");
    assert!(
        e.history > 0 && log.contains("integer out of range") && log.contains("[saved:81]"),
        "{log}"
    );
}
