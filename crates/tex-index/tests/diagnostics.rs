//! MakeIndex transcript checks for comments and style line endings.

use tex_index::{Command, File, Files, Limits, Output, Severity, run};

fn with_style(style: &[u8]) -> Output {
    let command = Command::parse(["-s", "test.ist", "test.idx"]).unwrap();
    let files = Files {
        inputs: command.inputs,
        output: "test.ind".into(),
        transcript: "test.ilg".into(),
    };
    run(
        &files,
        &command.options,
        Limits::default(),
        &mut |name, _| {
            let data = match name {
                "test.ist" => style,
                "test.idx" => b"\\indexentry{X}{1}\n",
                _ => return None,
            };
            Some(File {
                path: name.into(),
                data: data.into(),
            })
        },
    )
}

#[test]
fn a_comment_can_replace_a_quoted_attribute_without_changing_it() {
    let output = with_style(
        b"preamble \"top\"\npreamble % unchanged\nquote \n % unchanged\npostamble \"end\"\nsuffix_mp % last",
    );
    assert_eq!(output.worst, None);
    assert_eq!(output.ind, b"top\n  \\item X, 1end");
    assert!(
        String::from_utf8_lossy(&output.ilg)
            .contains(".....done (5 attributes redefined, 0 ignored).")
    );
}

#[test]
fn carriage_return_is_data_unless_followed_by_a_line_feed() {
    let output =
        with_style(b"prea\rMble \"skip\"\r\npreamble\r\n\"a\r\nb\rc\"\r\npostamble \"\"\r\n");
    assert_eq!(output.worst, Some(Severity::Error));
    assert_eq!(output.ind, b"a\nb\rc\n  \\item X, 1");
    let log = String::from_utf8_lossy(&output.ilg);
    assert!(log.contains("line = 1):\n   -- Unknown specifier prea\rmble."));
    assert!(log.contains("done (2 attributes redefined, 1 ignored)."));
}
