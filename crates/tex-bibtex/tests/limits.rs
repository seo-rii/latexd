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
    let database = "@book{a, title = {A}}\n@book{b, title = {B}}";
    run_files(&style, database)
}

fn run_files(style: &str, database: &str) -> Output {
    let options = Options {
        limits: LIMITS,
        ..Options::default()
    };
    run_with(&options, style, database)
}

fn run_default(style: &str, database: &str) -> Output {
    run_with(&Options::default(), style, database)
}

fn run_with(options: &Options, style: &str, database: &str) -> Output {
    run("job", options, &mut |_, kind| {
        let text = match kind {
            FileKind::Aux => "\\citation{*}\n\\bibstyle{s}\n\\bibdata{d}\n",
            FileKind::Bst => style,
            FileKind::Bib => database,
        };
        Some(Arc::from(text.as_bytes()))
    })
}

fn assert_stopped(code: &str, message: &str) {
    assert_fatal(&run_style(code), code, message);
}

fn assert_fatal(output: &Output, code: &str, message: &str) {
    assert_fatal_message(output, code, message);
    assert!(output.bbl.len() + output.blg.len() < 2 * LIMITS.output + 1000);
}

fn assert_fatal_message(output: &Output, code: &str, message: &str) {
    let last = output.messages.last().expect("there should be a message");
    assert_eq!(last.severity, Severity::Fatal, "{code}");
    assert!(last.text.contains(message), "{code}: {}", last.text);
    assert_eq!(output.status(), 3);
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
        "call each other 10000 times",
    );
    assert_stopped(
        "FUNCTION {book} { call.type$ \"after\" write$ } READ ITERATE {book}",
        "call each other 10000 times",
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
    let output = run_default(style, &entries);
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

#[test]
fn deep_nesting() {
    let (open, close) = ("{".repeat(200_000), "}".repeat(200_000));
    run_style(&format!(
        "FUNCTION {{x}} {open} #1 {close} READ EXECUTE {{x}}"
    ));
    run_style(&format!("FUNCTION {{x}} {open}"));
    run_style(&format!(
        "FUNCTION {{x}} {{ \"{open}a{close}\" duplicate$ #1 \"{{ff}}{open}{close}\" format.name$ write$\n\
         duplicate$ purify$ write$ \"t\" change.case$ #1 text.prefix$ write$ }} READ EXECUTE {{x}}"
    ));
}

#[test]
fn strings_that_contain_strings() {
    let style = "ENTRY {title} {} {}\nFUNCTION {book} {}\nREAD\n";
    let mut database = "@string{s0 = {ten bytes.}}\n".to_owned();
    for index in 1..40 {
        let last = index - 1;
        database += &format!("@string{{s{index} = s{last} # s{last}}}\n");
    }
    let output = run_files(style, &database);
    assert_fatal(&output, "doubled strings", "need more than 1000000 bytes");

    // Every value is short enough, but there are many of them.
    let long = format!("@string{{long = {{{}}}}}\n", "x".repeat(200_000));
    let fields = "title = long,".repeat(1000);
    let output = run_files(style, &format!("{long}@book{{a, {fields}}}"));
    assert_fatal(
        &output,
        "repeated fields",
        "did not end after 1000000 steps",
    );
}

#[test]
fn many_fields_and_entries() {
    let fields: String = (0..2000).map(|index| format!("f{index} ")).collect();
    let style = format!("ENTRY {{{fields}}} {{}} {{}}\nFUNCTION {{book}} {{}}\nREAD\n");
    let database: String = (0..2000)
        .map(|index| format!("@book{{k{index},}}\n"))
        .collect();
    let output = run_files(&style, &database);
    assert_fatal(&output, "large tables", "need more than 1000000 bytes");
}

#[test]
fn the_default_limits_are_enough_for_large_collaborations() {
    let people: String = (0..3000)
        .map(|index| format!("Person{index}, A. B.\n and "))
        .collect();
    let database: String = (0..10)
        .map(|index| format!("@article{{k{index}, author = {{{people}others}}}}\n"))
        .collect();
    // As the usual styles do it: once for the list, once to sort.
    let style = "ENTRY {author} {} {}\nINTEGERS {i n}\nSTRINGS {s t}\n\
        FUNCTION {names} {'s := s num.names$ 'n := #1 'i := \"\"\n\
          {i n > {#0} {#1} if$}\n\
          {s i \"{vv~}{ll}{, jj}{, f.}\" format.name$ 't := t \"others\" =\n\
             {\" et al.\" *} {\", \" * t *} if$ i #1 + 'i :=}\n\
          while$}\n\
        FUNCTION {article} {author names write$ newline$}\n\
        FUNCTION {presort} {author names purify$ \"l\" change.case$\n\
          #1 entry.max$ substring$ 'sort.key$ :=}\n\
        READ\nITERATE {presort}\nSORT\nITERATE {call.type$}\n";
    let output = run_default(style, &database);
    assert_eq!(output.worst, None);
    assert!(output.bbl.ends_with(b" et al.\n"));
}

#[test]
fn long_texts_with_many_line_breaks() {
    let output = run_default(
        "ENTRY {} {} {}\nINTEGERS {i}\nREAD\n\
         FUNCTION {x} {\"many words \" {i #20 <} {duplicate$ * i #1 + 'i :=} while$ write$}\n\
         EXECUTE {x}\n",
        "",
    );
    assert_ne!(output.status(), 3);
    assert_eq!(output.bbl.len(), 11_833_882);
}

#[test]
fn many_short_messages() {
    let output = run_default(
        "ENTRY {} {} {}\nFUNCTION {x} { {#1} {\"\" warning$} while$ }\nREAD\nEXECUTE {x}\n",
        "",
    );
    assert_fatal_message(&output, "messages", "The output is longer than");
    assert!(output.messages.len() < 1_000_000);
}

#[test]
fn texts_that_are_too_long_for_the_output() {
    // The text has 524288 bytes, which is not too much for the memory.
    let text = "\"xy\" {i #18 <} {duplicate$ * i #1 + 'i :=} while$";
    for (code, message) in [
        ("write$", "The output is longer"),
        ("top$", "The output is longer"),
        ("warning$", "The output is longer"),
        ("chr.to.int$", "The output is longer"),
        ("duplicate$ *", "The strings need more"),
        ("#1 \"{ff}{ll}{ff}\" format.name$", "The strings need more"),
    ] {
        let code = format!("INTEGERS {{i}} FUNCTION {{x}} {{ {text} {code} }} READ EXECUTE {{x}}");
        let output = run_style(&code);
        assert_fatal(&output, &code, message);
        assert!(output.bbl.len() + output.blg.len() < LIMITS.output + 1000);
    }
}

#[test]
fn global_strings_hold_long_fields_but_not_long_results() {
    let style = "ENTRY {title} {} {}\nSTRINGS {s}\nFUNCTION {show}\n\
        {'s := s text.length$ int.to.str$ write$ newline$}\n\
        FUNCTION {book} {title show title \"\" * show title \"x\" * show}\n\
        READ\nITERATE {call.type$}\n";
    let output = run_default(
        style,
        &format!("@book{{a, title = {{{}}}}}\n", "x".repeat(250_000)),
    );
    // As in BibTeX, which has a place of this size for results.
    assert_eq!(output.bbl, b"250000\n250000\n200000\n");
    assert_eq!(output.worst, Some(Severity::Warning));
}
