//! Documents with `\special`. What they expect was compared with xdvipdfmx.

use crate::host::{FileKind, Host, HostFile};
use crate::pdf::page::{DestId, DestKind, PageOp};
use crate::pdfstate::{Action, Object, Spec, Target};
use crate::state::{Config, Engine, Program};

/// Pages of 300 by 200 PDF units with the font cmr10 as `\r` and `\s` for `\special`.
const START: &str = r"\catcode`\{=1 \catcode`\}=2 \catcode`\#=6 \font\r=cmr10 \r
\pdfpagewidth=301.125pt \pdfpageheight=200.75pt \hsize=200pt \parindent=0pt
\baselineskip=20pt \def\s#1{\special{#1}}
";

struct Files(String);

impl Host for Files {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        let data: &[u8] = match (name, kind) {
            ("main.tex", _) => self.0.as_bytes(),
            ("cmr10.tfm", _) => include_bytes!("../../../tex-fonts/assets/classic/tfm/cmr10.tfm"),
            _ => return None,
        };
        Some(HostFile {
            path: name.into(),
            data: data.into(),
        })
    }
}

fn run(body: &str) -> Box<Engine> {
    let text = format!("{START}{body}\\end\n");
    let config = Config {
        program: Program::XeTex,
        ..Config::default()
    };
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut engine = Engine::initex(config, Some(Box::new(Files(text))));
            engine.run("main.tex");
            engine
        })
        .unwrap()
        .join()
        .unwrap()
}

fn log(engine: &Engine) -> String {
    String::from_utf8_lossy(&engine.log_file).into_owned()
}

/// The literals of a page as text.
fn literals(engine: &Engine, page: usize) -> Vec<String> {
    let page = engine.pdf.pages.get(page).unwrap();
    let literal = |op: &PageOp| match op {
        PageOp::Literal { data, .. } => Some(String::from_utf8_lossy(data).into_owned()),
        PageOp::Save { .. } => Some("q".into()),
        PageOp::Restore { .. } => Some("Q".into()),
        _ => None,
    };
    page.ops.iter().filter_map(literal).collect()
}

/// A rectangle in PDF units, rounded, from the lower left corner of the page.
fn rect(engine: &Engine, page: usize, index: usize) -> [i64; 4] {
    let page = engine.pdf.pages.get(page).unwrap();
    let rect = page.annotations[index].rect;
    [
        rect.left,
        page.height - rect.bottom,
        rect.right,
        page.height - rect.top,
    ]
    .map(|value| (f64::from(value) / crate::pdf::output::SP_PER_BP).round() as i64)
}

#[test]
fn colors_stay_open_on_later_pages() {
    let engine = run(r"\shipout\hbox{\s{color push rgb 1 0 0}a}
\shipout\hbox{b\s{color pop}c\s{color pop}\s{color push rgb 2 0 0}}");
    assert_eq!(literals(&engine, 0), ["1 0 0 RG 1 0 0 rg"]);
    assert_eq!(
        literals(&engine, 1),
        ["1 0 0 RG 1 0 0 rg", "0 G 0 g"],
        "{}",
        log(&engine)
    );
    assert_eq!(log(&engine).matches("xdvipdfmx:warning").count(), 2);
}

#[test]
fn transformations_are_saved_and_closed() {
    let engine = run(
        r"\shipout\hbox{\s{pdf:btrans rotate 90 scale 2}a\s{pdf:etrans}\s{x:gsave}\s{x:rotate 90}}",
    );
    assert_eq!(
        literals(&engine, 0),
        [
            "q",
            "0 2 -2 0 0 0 cm",
            "Q",
            "0 G 0 g",
            "q",
            "0 1 -1 0 0 0 cm",
            "Q"
        ]
    );
    assert!(log(&engine).contains("open at the end of the page"));
}

#[test]
fn the_rendering_mode_is_followed_by_code() {
    let engine = run(r"\shipout\hbox{\s{x:renderingmode 2 0.3}a\s{x:renderingmode 1 2 0 0 1 RG}b}");
    assert_eq!(literals(&engine, 0), ["2 Tr 0.3", "1 Tr 2 0 0 1 RG"]);
}

#[test]
fn a_link_has_a_rectangle_in_each_line() {
    let engine = run(
        r"\shipout\vbox{\hbox{\kern10pt\s{pdf:bann <</Subtype/Link/A<</S/GoTo/D(x)>>>>}\hbox{ab}\kern50pt}
\hbox{cd}\hbox{e\s{pdf:eann}f}}",
    );
    let page = engine.pdf.pages.get(0).unwrap();
    // The link starts in a box, so it goes on in the boxes of the same level.
    assert_eq!(page.annotations.len(), 3);
    let first = rect(&engine, 0, 0);
    assert_eq!((first[0], first[2]), (82, 92));
    let Spec::Link { action, .. } = &page.annotations[0].spec else {
        panic!("not a link");
    };
    let expected = Action::Goto {
        file: None,
        target: Target::Dest(DestId::Name(b"x"[..].into())),
        new_window: None,
    };
    assert_eq!(**action, expected);
}

#[test]
fn destinations_and_annotations_follow_the_transformation() {
    let engine = run(r"\shipout\hbox{\s{pdf:btrans scale 2 rotate 90}\kern10bp
\s{pdf:ann width 10bp height 5bp depth 1bp <</Subtype/Text>>}\s{pdf:dest (a) [@thispage /XYZ @xpos @ypos null]}\s{pdf:etrans}
\s{pdf:dest (a) [@thispage /Fit]}}");
    let page = engine.pdf.pages.get(0).unwrap();
    assert_eq!(rect(&engine, 0, 0), [62, 148, 74, 168]);
    assert_eq!(page.dests.len(), 1);
    assert_eq!(page.dests[0].kind, DestKind::Xyz { zoom: None });
    let up = f64::from(page.height - page.dests[0].rect.top) / crate::pdf::output::SP_PER_BP;
    assert!((up - 148.0).abs() < 0.01, "{up}");
    assert!(log(&engine).contains("already defined"));
}

#[test]
fn objects_are_changed_until_they_are_closed() {
    let engine = run(
        r"\shipout\hbox{\s{pdf:obj @a [1 2]}\s{pdf:put @a 3 @b}\s{pdf:close @a}\s{pdf:put @a 4}
\s{pdf:obj @b <</X 1>>}\s{pdf:put @b <</X 2/Y @page1>>}\s{pdf:put @catalog <</Foo @a>>}
\s{pdf:put @resources <</ExtGState <</a 1>>>>}\s{pdf:put @resources <</ExtGState <</b 2>>>>}
\s{pdf:docinfo <</Title(one)/Author(x)>>}\s{pdf:docinfo <</Title(two)/Subject()>>}
\s{pdf:names /EmbeddedFiles (k) (v)}\s{pdf:names /EmbeddedFiles (a) (w)}}",
    );
    let state = &engine.pdf;
    let raw = |name: &str| {
        let object = state.special.names[name.as_bytes()].object;
        match state.object(object) {
            Some(Object::Raw(raw)) => String::from_utf8(raw.data.to_vec()).unwrap(),
            other => panic!("{other:?}"),
        }
    };
    let b = state.special.names[&b"b"[..]].object;
    assert_eq!(raw("a"), format!("[1 2 3 {b} 0 R]"));
    let page = state.page_objects[&1];
    assert_eq!(raw("b"), format!("<< /X 2 /Y {page} 0 R >>"));
    assert_eq!(state.info, b"/Title (two) /Author (x)");
    assert_eq!(
        state.names,
        b"/EmbeddedFiles << /Names [(a) (w) (k) (v)] >>"
    );
    let page = state.pages.get(0).unwrap();
    assert_eq!(
        page.resources.as_deref(),
        Some(&b"/ExtGState << /a 1 /b 2 >>"[..])
    );
    assert!(log(&engine).contains("@a cannot be changed"));
    // Everything that the catalog refers to is in the file.
    let pdf = &engine.outputs["main.pdf"];
    assert!(pdf.starts_with(b"%PDF-1.5"));
}

#[test]
fn a_form_keeps_its_contents_and_can_be_used_again() {
    let engine = run(
        r"\shipout\hbox{\s{pdf:bxobj @f width 20bp height 8bp depth 2bp}x\s{pdf:exobj}%
\s{pdf:uxobj @f}\s{pdf:uxobj @f scale 2}y}",
    );
    let page = engine.pdf.pages.get(0).unwrap();
    let objects: Vec<i32> = page
        .ops
        .iter()
        .filter_map(|op| match op {
            PageOp::Object { object, .. } => Some(*object),
            _ => None,
        })
        .collect();
    assert_eq!(objects.len(), 2);
    let Some(Object::Form(form)) = engine.pdf.object(objects[0]) else {
        panic!("not a form");
    };
    let contents = form.contents.as_ref().unwrap();
    assert_eq!((contents.chars.len(), contents.chars[0].h), (1, 0));
    assert_eq!(page.chars.len(), 1);
}

#[test]
fn bookmarks_have_levels() {
    let engine = run(
        r"\shipout\hbox{\s{pdf:out [] 1 <</Title(a)/A<</S/GoTo/D(x)>>>>}\s{pdf:out 3 <</Title(b)>>}\s{pdf:out 1 <</Title(c)>>}\s{pdf:out [1] 1 <</Title(d)>>}}",
    );
    let entries: Vec<(i32, i32, String)> = engine
        .pdf
        .outlines
        .iter()
        .map(|&number| match engine.pdf.object(number) {
            Some(Object::Outline(entry)) => (
                entry.level.unwrap(),
                entry.count,
                String::from_utf8(entry.title.to_vec()).unwrap(),
            ),
            other => panic!("{other:?}"),
        })
        .collect();
    let entry = |level, count, title: &str| (level, count, title.to_owned());
    assert_eq!(
        entries,
        [entry(1, 1, "(a)"), entry(3, -1, "(b)"), entry(1, -1, "(c)")]
    );
}

#[test]
fn page_sizes_last_until_they_change() {
    let engine = run(r"\pdfpagewidth=0pt\pdfpageheight=0pt
\shipout\hbox{a}\shipout\hbox{\s{papersize=100bp,50bp}}\shipout\hbox{\s{landscape}}");
    let size = |page: usize| {
        let page = engine.pdf.pages.get(page).unwrap();
        [page.width, page.height]
            .map(|size| (f64::from(size) / crate::pdf::output::SP_PER_BP).round() as i32)
    };
    assert_eq!(
        [size(0), size(1), size(2)],
        [[595, 842], [100, 50], [50, 100]]
    );
}

#[test]
fn unknown_commands_are_reported() {
    let engine = run(r"\shipout\hbox{\s{pdf:foo bar}\s{tx}\s{pdf:image (none.png)}a}");
    assert_eq!(
        log(&engine).matches("xdvipdfmx:warning").count(),
        3,
        "{}",
        log(&engine)
    );
    assert_eq!(engine.pdf.pages.len(), 1);
}
