//! Styles that never end, or that need all memory, must stop with an error.

use std::sync::Arc;

use tex_bibtex::{FileKind, Limits, Options, Output, Severity, run};

const LIMITS: Limits = Limits {
    steps: 1_000_000,
    memory: 1_000_000,
    output: 100_000,
};

fn run_style(code: &str) -> Output {
    let style = format!("ENTRY {{title}} {{}} {{}}\nSTRINGS {{s}}\n{code}\n");
    let options = Options {
        limits: LIMITS,
        ..Options::default()
    };
    run("job", &options, &mut |_, kind| {
        let text = match kind {
            FileKind::Aux => "\\citation{*}\n\\bibstyle{s}\n\\bibdata{d}\n",
            FileKind::Bst => &style,
            FileKind::Bib => "@book{a, title = {A}}\n@book{b, title = {B}}",
        };
        Some(Arc::from(text.as_bytes()))
    })
}

fn assert_stopped(code: &str, message: &str) {
    let output = run_style(code);
    let last = output.messages.last().expect("there should be a message");
    assert_eq!(last.severity, Severity::Fatal, "{code}");
    assert!(last.text.contains(message), "{code}: {}", last.text);
    assert_eq!(output.status(), 3);
    assert!(output.bbl.len() + output.blg.len() < 2 * LIMITS.output + 1000);
}

#[test]
fn endless_loops() {
    assert_stopped(
        "FUNCTION {x} { {#1} {} while$ } READ EXECUTE {x}",
        "did not end after 1000000 steps",
    );
    assert_stopped(
        "FUNCTION {x} { {#1} {{#1} 'skip$ while$} while$ } READ EXECUTE {x}",
        "did not end",
    );
}

#[test]
fn a_type_that_calls_itself() {
    assert_stopped(
        "FUNCTION {book} { call.type$ } READ ITERATE {book}",
        "did not end",
    );
    assert_stopped(
        "FUNCTION {book} { call.type$ \"after\" write$ } READ ITERATE {book}",
        "did not end",
    );
}

#[test]
fn growing_strings() {
    assert_stopped(
        "FUNCTION {x} { \"ab\" {#1} {duplicate$ *} while$ } READ EXECUTE {x}",
        "The strings need more than 1000000 bytes",
    );
    assert_stopped(
        "FUNCTION {x} { \"\" {#1} {title * duplicate$} while$ } READ ITERATE {x}",
        "",
    );
}

#[test]
fn growing_stack() {
    assert_stopped("FUNCTION {x} { {#1} {#1} while$ } READ EXECUTE {x}", "");
}

#[test]
fn growing_output() {
    assert_stopped(
        "FUNCTION {x} { {#1} {\"some text\" write$ newline$} while$ } READ EXECUTE {x}",
        "The output is longer than 100000 bytes",
    );
    assert_stopped(
        "FUNCTION {x} { {#1} {\"some text\" write$} while$ } READ EXECUTE {x}",
        "The output is longer than 100000 bytes",
    );
    assert_stopped(
        "FUNCTION {x} { {#1} {pop$ #2 pop$} while$ } READ EXECUTE {x}",
        "The output is longer than 100000 bytes",
    );
    assert_stopped(
        "FUNCTION {x} { {#1} {\"some text\" top$} while$ } READ EXECUTE {x}",
        "The output is longer than 100000 bytes",
    );
}

#[test]
fn the_default_limits_are_enough_for_long_lists() {
    let entries: String = (0..5000)
        .map(|index| format!("@book{{k{index}, title = {{Title number {index}}}}}\n"))
        .collect();
    let style = "ENTRY {title} {} {}\nFUNCTION {book} {title \"t\" change.case$ write$ newline$}\n\
        READ\nITERATE {call.type$}\n";
    let output = run("job", &Options::default(), &mut |_, kind| {
        let text = match kind {
            FileKind::Aux => "\\citation{*}\n\\bibstyle{s}\n\\bibdata{d}\n",
            FileKind::Bst => style,
            FileKind::Bib => &entries,
        };
        Some(Arc::from(text.as_bytes()))
    });
    assert_eq!(output.worst, None);
    assert_eq!(
        output.bbl.iter().filter(|&&byte| byte == b'\n').count(),
        5000
    );
}

#[test]
fn many_messages_about_one_text() {
    let braces = "}".repeat(100_000);
    for code in [
        "num.names$ pop$",
        "#1 \"{ll}\" format.name$ pop$",
        "purify$ width$ pop$",
    ] {
        assert!(
            run_style(&format!(
                "FUNCTION {{x}} {{ \"{braces}\" {code} }} READ EXECUTE {{x}}"
            ))
            .blg
            .len()
                < 1_000_000
        );
    }
}

#[test]
fn long_formats_and_names() {
    let format = "{ff}".repeat(50_000);
    let name = "x ".repeat(100_000);
    let output = run_style(&format!(
        "FUNCTION {{x}} {{ \"{name} y\" #1 \"{format}\" format.name$ write$ }}\n\
         READ\nEXECUTE {{x}}"
    ));
    assert_eq!(output.status(), 3);
}
