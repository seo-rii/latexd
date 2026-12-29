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
                    .join(name),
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
    let source = String::from(r#"\message{[\answer/\directlua{tex.sprint(tostring(x))}]}\end"#);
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
