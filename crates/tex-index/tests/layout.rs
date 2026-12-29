//! Page lists and the warnings that accompany them.

use tex_index::{File, Files, Limits, Options, run};

fn index(entries: &[(&str, &str)]) -> (String, String) {
    let files = Files {
        inputs: vec!["job.idx".into()],
        output: "job.ind".into(),
        transcript: "job.ilg".into(),
    };
    let input: String = entries
        .iter()
        .map(|(key, page)| format!("\\indexentry{{{key}}}{{{page}}}\n"))
        .collect();
    let output = run(
        &files,
        &Options::default(),
        Limits::default(),
        &mut |name, _| {
            (name == "job.idx").then(|| File {
                path: name.to_owned(),
                data: input.as_bytes().into(),
            })
        },
    );
    assert_eq!(output.accepted, entries.len() as u64);
    (
        String::from_utf8(output.ind).unwrap(),
        String::from_utf8(output.ilg).unwrap(),
    )
}

#[test]
fn only_the_first_field_sets_the_page_type() {
    // With the default precedence, 'a' and '26' have equal numeric values.
    let (ind, log) = index(&[("X", "a-1"), ("X|b", "26-1")]);
    assert!(ind.contains(r"\item X, a-1, \b{26-1}"));
    assert!(!log.contains("Conflicting entries"));

    let (ind, log) = index(&[("X", "1-a"), ("X|b", "1-26")]);
    assert!(ind.contains(r"\item X, 1-a, \b{1-26}"));
    assert!(log.contains("Conflicting entries"));
}

#[test]
fn a_change_of_page_type_breaks_a_run() {
    let (ind, _) = index(&[("X", "a"), ("X|(", "26")]);
    assert!(ind.contains(r"\item X, a, 26"));

    let (ind, _) = index(&[("X|b", "a-1"), ("X|b", "26-2")]);
    assert!(ind.contains(r"\item X, \b{a-1}, \b{26-2}"));

    let (ind, _) = index(&[("X", "1-25"), ("X", "1-a"), ("X", "1-27")]);
    assert!(ind.contains(r"\item X, 1-25--1-27"));
}
