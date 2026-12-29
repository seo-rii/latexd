#![cfg(feature = "luatex")]
//! Category code table behavior checked in LuaTeX 1.17 INITEX.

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
    let input = format!(
        r"\catcode123=1 \catcode125=2
\def\report{{\message{{[\the\catcodetable:\the\catcode64,\the\catcode123,\the\catcode65279,\the\catcode256]}}}}
{body}
"
    );
    let mut engine = Engine::initex(config, Some(Box::new(Project(input))));
    engine.run("check");
    engine
}

fn successful_log(e: &Engine) -> String {
    let text = String::from_utf8_lossy(&e.log_file);
    assert_eq!(e.history, 0, "{text}");
    text.replace('\n', "")
}

#[test]
fn init_and_copy_are_independent_of_group_exit() {
    let e = run(r"
\initcatcodetable32767
\begingroup
  \catcode64=11 \catcode256=13 \savecatcodetable2
  \catcodetable32767 \report
  \catcodetable2 \report
\endgroup
\report \catcodetable2 \report \end");
    let text = successful_log(&e);
    assert!(text.contains("[32767:12,12,9,12]"), "{text}");
    assert!(text.contains("[0:12,1,9,12]"), "{text}");
    assert_eq!(text.matches("[2:11,1,9,13]").count(), 2, "{text}");
}

#[test]
fn nested_assignments_restore_the_table_they_modified() {
    let e = run(r"
\savecatcodetable1
\begingroup
  \catcode64=11
  \advance\catcodetable by 1
  \catcode64=13
  \begingroup
    \global\catcode64=6
    \catcodetable0 \report
  \endgroup
  \report
\endgroup
\report \catcodetable1 \report \end");
    let text = successful_log(&e);
    assert!(text.contains("[0:11,1,9,12]"), "{text}");
    assert!(text.contains("[0:12,1,9,12]"), "{text}");
    assert_eq!(text.matches("[1:6,1,9,12]").count(), 2, "{text}");
}

#[test]
fn replacement_cancels_old_group_restorations_and_reset_uses_initial_codes() {
    let e = run(r"
\initcatcodetable1
\begingroup
  \catcode64=11 \catcodetable1 \savecatcodetable0
\endgroup
\report
\begingroup \global\catcodetable1 \endgroup
\report \end");
    let text = successful_log(&e);
    assert!(text.contains("[0:12,12,9,12]"), "{text}");
    assert!(text.contains("[1:12,12,9,12]"), "{text}");
}

#[test]
fn invalid_table_numbers_and_overwriting_the_selected_table_are_errors() {
    let e = run(r"
\catcodetable1 \initcatcodetable0 \savecatcodetable0
\initcatcodetable32768 \catcodetable-1 \report \end");
    let text = String::from_utf8_lossy(&e.log_file).replace('\n', "");
    assert!(e.history > 0);
    assert_eq!(text.matches("Invalid \\catcode table").count(), 5, "{text}");
    assert!(text.contains("[0:12,1,9,12]"), "{text}");
}

#[test]
fn restored_format_selects_the_saved_unicode_table() {
    let ini = run(r"
\savecatcodetable7 \catcodetable7
\catcode64=11 \catcode256=13
\def\with@at{okay} \dump");
    successful_log(&ini);
    let body = String::from(r"\message{[\with@at]}\report \catcodetable0 \report \end");
    let mut restored = Engine::from_format(
        Config::default(),
        Some(Box::new(Project(body))),
        &ini.outputs["check.fmt"],
    )
    .unwrap();
    restored.run("after");
    let text = successful_log(&restored);
    assert!(text.contains("[okay]"), "{text}");
    assert!(text.contains("[7:11,1,9,13]"), "{text}");
    assert!(text.contains("[0:12,1,9,12]"), "{text}");
}
