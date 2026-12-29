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

fn synthetic(options: &[&str], entries: &[u8], style: &[u8]) -> Output {
    with_log(options, entries, style, None)
}

fn with_log(options: &[&str], entries: &[u8], style: &[u8], log: Option<&[u8]>) -> Output {
    let command = Command::parse(
        options
            .iter()
            .copied()
            .chain(["-s", "sample.ist", "sample.idx"]),
    )
    .unwrap();
    let files = Files {
        inputs: command.inputs,
        output: "sample.ind".into(),
        transcript: "sample.ilg".into(),
    };
    run(
        &files,
        &command.options,
        Limits::default(),
        &mut |name, _| {
            let data = match name {
                "sample.idx" => entries,
                "sample.ist" => style,
                "sample.log" => log?,
                _ => return None,
            };
            Some(File {
                path: name.to_owned(),
                data: data.into(),
            })
        },
    )
}

#[test]
fn a_keyword_cut_off_at_eof_counts_without_producing_an_entry() {
    for data in [b"\\indexentr".as_slice(), b"\\indexentry{x}  "] {
        let out = synthetic(&[], data, b"");
        assert_eq!((out.status(), out.accepted, out.rejected), (1, 1, 0));
        assert!(out.ind.is_empty());
        assert!(lossy(&out.ilg).ends_with("...done (1 entries accepted, 0 rejected).\n"));
        assert_eq!(
            out.messages.last().unwrap().text,
            "No valid index entries collected"
        );
    }
    for (data, rejected) in [
        (b"x\n".as_slice(), 1),
        (b"  ", 0),
        (b"x\r\n", 1),
        (b"\\indexentry{x}\n", 1),
        (b"\\indexentry{x}{", 1),
    ] {
        let out = synthetic(&[], data, b"");
        assert_eq!((out.status(), out.accepted, out.rejected), (0, 0, rejected));
    }
}

#[test]
fn an_unknown_style_key_skips_whitespace_before_its_value() {
    let entries = b"\\indexentry{a}{1}\n";
    let out = synthetic(&["-g"], entries, b"unknown \n \t\nquote '+'\n");
    assert_eq!(out.status(), 1);
    assert_eq!(out.messages[0].line, Some(3));
    let out = synthetic(&["-g"], entries, b"unknown % comment\nquote '+'\n");
    assert_eq!(out.status(), 0);
    assert_eq!(out.messages[0].line, Some(1));
}

#[test]
fn equal_escape_and_quote_restore_both_defaults() {
    let style = b"quote '*'\nescape '*'\n";
    let entries = b"\\indexentry{a\"!b}{1}\n\\indexentry{c\\\"!d}{2}\n";
    let out = synthetic(&[], entries, style);
    assert_eq!(out.ind, synthetic(&[], entries, b"").ind);
    assert_eq!(out.worst, Some(Severity::Error));
    assert_eq!(synthetic(&["-g"], entries, style).status(), 1);
}

#[test]
fn page_counter_uses_the_final_numeric_marker() {
    for (log, mode, page) in [
        ("[12][x]\n[ 13]", "odd", "13"),
        ("[ 8]", "any", "9"),
        ("[a47]", "odd", "a49"),
        ("[1] [2] [7a]", "even", "8"),
        ("[8] [x]", "even", "10"),
    ] {
        let output = with_log(
            &["-p", mode],
            b"\\indexentry{a}{1}\n",
            b"",
            Some(log.as_bytes()),
        );
        assert_eq!(output.status(), 0);
        assert!(lossy(&output.ind).contains(&format!("\\setcounter{{page}}{{{page}}}")));
    }
}

#[test]
fn page_counter_warnings_precede_the_banner_even_for_an_empty_index() {
    for log in [b"".as_slice(), b"no page [ 9]"] {
        let output = with_log(&["-p", "any"], b"", b"", Some(log));
        assert_eq!(output.worst, Some(Severity::Warning));
        assert!(output.ilg.starts_with(
            b"Couldn't find any page number in sample.log...ignored\nThis is makeindex, version "
        ));
    }
    let output = synthetic(&["-p", "any"], b"", b"");
    assert_eq!(output.status(), 1);
    assert_eq!(
        output.messages[0].text,
        "Source log file sample.log not found"
    );
}

#[test]
fn unknown_style_names_preserve_non_utf8_bytes() {
    let out = synthetic(&[], b"", b"BAD\xe9 3\nq\xff");
    let text = b"Unknown specifier bad\xe9.";
    assert!(out.ilg.windows(text.len()).any(|w| w == text));
    let text = b"No attribute for specifier q\xff (premature EOF)";
    assert!(out.ilg.windows(text.len()).any(|w| w == text));
}

#[test]
fn a_style_error_stops_at_the_first_invalid_value() {
    let output = synthetic(&[], b"", b"actual '\r\npage_precedence \"rnxxxX\"\n");
    assert_eq!(output.messages[0].text, "No character (premature EOF)");
    assert_eq!(output.messages[0].line, Some(1));
    assert_eq!(
        output.messages[1].text,
        "Unknow type `x' in page precedence specification"
    );
}

#[test]
fn escape_protects_a_quote_but_not_a_level_separator() {
    let entries = b"\\indexentry{a\\!b}{1}\n\\indexentry{c\\\"!d}{2}\n\\indexentry{e\\\\\"!f}{3}\n";
    let result = synthetic(&[], entries, b"");
    let text = lossy(&result.ind);
    assert!(text.contains("\\item a\\\n    \\subitem b, 1"));
    assert!(text.contains("\\item c\\\"\n    \\subitem d, 2"));
    assert!(text.contains("\\item e\\\\!f, 3"));
}

#[test]
fn a_newline_between_consecutive_pages_is_not_a_reported_line() {
    let output = synthetic(
        &[],
        b"\\indexentry{x}{1}\n\\indexentry{x}{2}\n",
        b"delim_n \",\\n\"\n",
    );
    assert!(lossy(&output.ind).contains("x, 1,\n2"));
    assert!(lossy(&output.ilg).contains("done (5 lines written, 0 warnings)"));
}

#[test]
fn a_malformed_roman_number_still_changes_the_kind_of_the_next_letter() {
    let result = synthetic(
        &[],
        b"\\indexentry{x}{1}\n\\indexentry{x}{xz}\n\\indexentry{x}{d}\n",
        b"",
    );
    assert_eq!((result.accepted, result.rejected), (2, 1));
    assert!(lossy(&result.ind).contains("\\item x, d, 1"));
}

#[test]
fn overflowing_number_keys_sort_as_text_even_in_german_order() {
    let entries = b"\\indexentry{2147483648}{1}\n\\indexentry{A}{2}\n\\indexentry{3}{3}\n\\indexentry{ b}{4}\n";
    let style = b"quote '+'\npreamble \"\"\npostamble \"\"\nitem_0 \"/\"\ngroup_skip \";\"\n";
    assert_eq!(
        synthetic(&[], entries, style).ind,
        b"/3, 3;/ b, 4/2147483648, 1;/A, 2"
    );
    assert_eq!(
        synthetic(&["-g"], entries, style).ind,
        b"/ b, 4;/2147483648, 1;/A, 2;/3, 3"
    );
}
