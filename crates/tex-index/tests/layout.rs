//! Page lists and the warnings that accompany them.

use tex_index::{Command, File, Files, Limits, run};

fn index(entries: &[(&str, &str)]) -> (String, String) {
    index_with("", "", entries)
}

fn index_with(flags: &str, style: &str, entries: &[(&str, &str)]) -> (String, String) {
    let command = Command::parse(flags.split_whitespace()).unwrap();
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
        &command.options,
        Limits::default(),
        &mut |name, _| {
            let data = match name {
                "job.idx" => input.as_bytes(),
                "job.ist" => style.as_bytes(),
                _ => return None,
            };
            Some(File {
                path: name.to_owned(),
                data: data.into(),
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
fn locale_order_and_letter_groups() {
    let entries = [("A", "1"), ("Ab", "2"), ("a", "3"), ("ab", "4")];
    assert!(!index_with("-L", "", &entries).0.contains(r"\indexspace"));
    for flags in ["-T", "-TL", "-LT"] {
        let (ind, _) = index_with(flags, "", &entries);
        assert_eq!(ind.matches(r"\indexspace").count(), 1);
        assert!(ind.contains("\\item Ab, 2\n\n  \\indexspace\n\n  \\item a, 3"));
    }
}

#[test]
fn a_parent_after_its_child_uses_an_empty_subitem() {
    let (ind, _) = index_with(
        "-l -s job.ist",
        "delim_1 \" / \"\n",
        &[("a !b", "2"), ("a ", "1"), ("a ", "3")],
    );
    assert!(ind.contains("\\item a \n    \\subitem b / 2\n    \\subitem  / 1, 3\n"));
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

#[test]
fn an_extra_opener_affects_the_separator_but_is_not_printed() {
    let entries = [("X", "1"), ("X|(", "2"), ("X|(", "4"), ("Y", "1")];
    let (ind, log) = index(&entries);
    assert!(ind.contains("\\item X, 1--2\n"));
    assert!(log.contains("Extra range opening operator"));
    assert!(log.contains("Unmatched range opening operator"));

    // With no new item the accepted pages alone determine the separator.
    let (ind, _) = index(&entries[..3]);
    assert!(ind.contains("\\item X, 1, 2\n"));

    // An extra opener in a new chapter interrupts the implicit range.
    let (ind, _) = index(&[
        ("X", "1-1"),
        ("X", "1-2"),
        ("X|(", "1-3"),
        ("X|(", "2-1"),
        ("X|)", "2-5"),
    ]);
    assert!(ind.contains("\\item X, 1-1, 1-3, 2-5\n"));
}
