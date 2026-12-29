//! Runs the files of `tests/cases`. `scripts/compare_tex_index.py --record` has written
//! what MakeIndex makes of them.

use std::path::{Path, PathBuf};

use tex_index::{Command, File, Files, Limits, Output, Severity, run};

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases")
}

fn check(name: &str) -> Output {
    let load = |name: &str| std::fs::read(folder().join(name)).ok();
    let options = load(&format!("{name}.opt")).unwrap_or_default();
    let options = String::from_utf8(options).unwrap();
    let command = Command::parse(options.split_whitespace()).unwrap();
    let files = Files {
        inputs: vec![format!("{name}.idx")],
        output: format!("{name}.ind"),
        transcript: format!("{name}.ilg"),
    };
    let output = run(
        &files,
        &command.options,
        Limits::default(),
        &mut |name, kind| {
            // MakeIndex names a style in the current directory like this.
            let path = match kind {
                tex_index::FileKind::Style => format!("./{name}"),
                _ => name.to_owned(),
            };
            load(name).map(|data| File {
                path,
                data: data.into(),
            })
        },
    );
    let expected = load(&files.output).expect("there should be a recorded .ind file");
    assert_eq!(lossy(&output.ind), lossy(&expected));
    assert!(output.ind == expected);
    let expected = load(&files.transcript).expect("there should be a recorded .ilg file");
    let banner = output.ilg.iter().position(|&byte| byte == b'\n').unwrap() + 1;
    assert_eq!(lossy(&output.ilg[banner..]), lossy(&expected));
    output
}

fn lossy(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

#[test]
fn the_order_of_words() {
    assert_eq!(check("order").worst, None);
}

#[test]
fn letter_order() {
    check("letters");
}

#[test]
fn german_order() {
    check("german");
}

#[test]
fn pages_and_ranges() {
    assert_eq!(check("ranges").worst, Some(Severity::Warning));
}

#[test]
fn only_explicit_ranges() {
    check("explicit");
}

#[test]
fn a_style_with_all_keys() {
    check("style");
}

#[test]
fn a_terminator_counts_towards_the_next_item_in_the_group() {
    assert_eq!(check("wrap").worst, None);
}

#[test]
fn the_last_counter_setting_controls_the_transcript_line_count() {
    let command = Command::parse(["-p", "7\n8", "-s", "page.ist", "page.idx"]).unwrap();
    let files = Files {
        inputs: command.inputs,
        output: "page.ind".to_owned(),
        transcript: "page.ilg".to_owned(),
    };
    let prefix = r#"setpage_prefix "\n\n\n<""#;
    let suffix = r#"setpage_suffix ">\n""#;
    for (settings, lines) in [
        ("", 2),
        (prefix, 3),
        (suffix, 1),
        (&format!("{prefix}\n{suffix}"), 1),
        (&format!("{suffix}\n{prefix}"), 3),
        (r#"setpage_suffix ">""#, 0),
    ] {
        let style = format!("preamble \"\"\npostamble \"\"\nitem_0 \"\"\n{settings}\n");
        let output = run(
            &files,
            &command.options,
            Limits::default(),
            &mut |name, _| {
                let data = match name {
                    "page.ist" => style.as_bytes(),
                    "page.idx" => b"\\indexentry{a|)}{1}\n",
                    _ => return None,
                };
                Some(File {
                    path: name.to_owned(),
                    data: data.into(),
                })
            },
        );
        let log = lossy(&output.ilg);
        assert!(log.contains(&format!("output = page.ind, line = {}", lines + 1)));
        assert!(log.contains(&format!("done ({lines} lines written, 1 warning)")));
    }
}

#[test]
fn broken_entries_and_styles() {
    let output = check("errors");
    assert_eq!(output.worst, Some(Severity::Error));
    assert_eq!(output.status(), 0);
    assert_eq!((output.accepted, output.rejected), (2, 17));
    let message = &output.messages[0];
    assert_eq!(message.file.as_deref(), Some("./errors.ist"));
}

#[test]
fn no_entries() {
    assert_eq!(check("empty").ind, b"");
}

#[test]
fn a_style_that_is_not_there() {
    let command = Command::parse(["-s", "gone.ist", "a.idx"]).unwrap();
    let files = Files {
        inputs: command.inputs,
        output: "a.ind".to_owned(),
        transcript: "a.ilg".to_owned(),
    };
    let output = run(
        &files,
        &command.options,
        Limits::default(),
        &mut |name, _| {
            (name == "a.idx").then(|| File {
                path: name.to_owned(),
                data: Vec::new().into(),
            })
        },
    );
    assert_eq!(output.worst, Some(Severity::Fatal));
    assert_eq!(output.status(), 1);
    assert_eq!(output.reads.len(), 2);
    assert_eq!(
        output.messages[0].text,
        "Index style file gone.ist not found"
    );
}
