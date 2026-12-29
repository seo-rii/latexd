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
