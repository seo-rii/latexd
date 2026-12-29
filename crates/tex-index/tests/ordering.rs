//! Ties between entries during the sort.

use tex_index::{File, Files, Limits, Options, run};

fn index(entries: &[(&str, &str)], options: Options) -> (String, String) {
    let files = Files {
        inputs: vec!["job.idx".into()],
        output: "job.ind".into(),
        transcript: "job.ilg".into(),
    };
    let input: String = entries
        .iter()
        .map(|(key, page)| format!("\\indexentry{{{key}}}{{{page}}}\n"))
        .collect();
    let output = run(&files, &options, Limits::default(), &mut |name, _| {
        (name == "job.idx").then(|| File {
            path: name.to_owned(),
            data: input.as_bytes().into(),
        })
    });
    assert_eq!(output.accepted, entries.len() as u64);
    (
        String::from_utf8(output.ind).unwrap(),
        String::from_utf8(output.ilg).unwrap(),
    )
}

#[test]
fn a_duplicate_can_be_separated_from_its_match_by_a_range_marker() {
    let entries = [
        ("x|(bf", "1"),
        ("x", "20"),
        ("x|)", "20"),
        ("x", "20"),
        ("x", "21"),
        ("x", "22"),
    ];
    // In a short list the two ordinary entries are never compared.
    let (ind, log) = index(&entries[..4], Options::default());
    assert!(ind.contains(r"\item x, \bf{1--20}, 20"));
    assert!(log.contains("9 comparisons"));

    let (ind, log) = index(&entries, Options::default());
    assert!(ind.contains(r"\item x, \bf{1--20}, 21, 22"));
    assert!(log.contains("15 comparisons"));
}

#[test]
fn equivalent_page_numbers_keep_the_spelling_chosen_by_the_sort() {
    let entries = [("x", "2"), ("x", "01"), ("x", "1"), ("x", "3")];
    let (ind, _) = index(&entries, Options::default());
    assert!(ind.contains(r"\item x, 1--3"));
}

#[test]
fn an_ambiguous_page_number_follows_the_previous_file() {
    let files = Files {
        inputs: vec!["front.idx".into(), "main.idx".into()],
        output: "job.ind".into(),
        transcript: "job.ilg".into(),
    };
    let output = run(
        &files,
        &Options::default(),
        Limits::default(),
        &mut |name, _| {
            let input = match name {
                "front.idx" => "\\indexentry{x}{iv}\n",
                "main.idx" => "\\indexentry{x}{c}\n\\indexentry{x}{1}\n",
                _ => return None,
            };
            Some(File {
                path: name.to_owned(),
                data: input.as_bytes().into(),
            })
        },
    );
    // After 'iv', 'c' is a Roman numeral and comes before the Arabic page.
    assert!(
        String::from_utf8(output.ind)
            .unwrap()
            .contains(r"\item x, iv, c, 1")
    );
}
