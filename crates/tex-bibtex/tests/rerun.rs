//! When a bibliography has to be made again.

use std::collections::BTreeMap;
use std::sync::Arc;

use tex_bibtex::{FileKind, Need, Options, Output, aux_files, need, run, uses_biber};

const STYLE: &str = "ENTRY {title} {} {}\n\
    FUNCTION {article} {cite$ write$ newline$}\nREAD\nITERATE {call.type$}\n";
const DATABASE: &str = "@article{a,} @article{b,}";

struct Project(BTreeMap<String, Arc<[u8]>>);

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let mut project = Self(BTreeMap::new());
        project.set("s.bst", STYLE);
        project.set("d.bib", DATABASE);
        for (name, text) in files {
            project.set(name, text);
        }
        project
    }

    fn set(&mut self, name: &str, text: &str) {
        self.0.insert(name.to_owned(), text.as_bytes().into());
    }

    fn read(&self) -> impl FnMut(&str, FileKind) -> Option<Arc<[u8]>> {
        |name, _| self.0.get(name).cloned()
    }

    fn run(&self) -> Output {
        run("job.aux", &Options::default(), &mut self.read())
    }

    fn need(&self, last: &Output) -> Need {
        need("job.aux", Some(last), &mut self.read())
    }

    /// `asked` are the files that TeX has looked for.
    fn aux_files(&self, asked: &[&str]) -> Vec<String> {
        let written: Vec<&str> = self.0.keys().map(String::as_str).collect();
        aux_files(asked, &written, &mut self.read())
    }
}

const AUX: &str = "\\relax\n\\citation{a}\n\\bibstyle{s}\n\\bibdata{d}\n";

#[test]
fn the_first_run_is_needed() {
    let project = Project::new(&[("job.aux", AUX)]);
    assert_eq!(need("job.aux", None, &mut project.read()), Need::Run);
    assert_eq!(project.run().bbl, b"a\n");
}

#[test]
fn page_numbers_and_repeated_citations_change_nothing() {
    let mut project = Project::new(&[("job.aux", AUX)]);
    let last = project.run();
    assert_eq!(project.need(&last), Need::Nothing);
    project.set(
        "job.aux",
        "\\relax\n\\citation{a}\n\\newlabel{x}{{1}{2}}\n\\citation{a}\n\
         \\bibstyle{s}\n\\bibdata{d}\n\\bibcite{a}{1}\n",
    );
    assert_eq!(project.need(&last), Need::Nothing);
}

#[test]
fn new_input_needs_a_run() {
    let changes = [
        ("job.aux", AUX.replace("{a}", "{b}")),
        (
            "job.aux",
            AUX.replace("\\bibstyle", "\\citation{b}\n\\bibstyle"),
        ),
        ("d.bib", DATABASE.replace('b', "c")),
        ("s.bst", STYLE.replace("cite$", "type$")),
    ];
    for (name, text) in changes {
        let mut project = Project::new(&[("job.aux", AUX)]);
        let last = project.run();
        project.set(name, &text);
        assert_eq!(project.need(&last), Need::Run, "{name}: {text}");
    }
}

#[test]
fn a_missing_file_can_appear() {
    let mut project = Project::new(&[("job.aux", &AUX.replace("{d}", "{d,e}"))]);
    let missing = Need::Missing(vec!["e.bib".to_owned()]);
    assert_eq!(need("job.aux", None, &mut project.read()), missing);
    let last = project.run();
    assert_eq!(last.bbl, b"a\n");
    assert_eq!(project.need(&last), Need::Nothing);
    project.set("e.bib", "@article{c,}");
    assert_eq!(project.need(&last), Need::Run);
}

#[test]
fn a_missing_style_is_reported_once() {
    let project = Project::new(&[("job.aux", &AUX.replace("{s}", "{t.bst}"))]);
    let missing = Need::Missing(vec!["t.bst".to_owned()]);
    assert_eq!(need("job.aux", None, &mut project.read()), missing);
}

#[test]
fn included_files_belong_to_the_main_file() {
    let mut project = Project::new(&[
        ("job.aux", "\\@input{one.aux}\n\\@input{two.aux}\n"),
        ("one.aux", "\\citation{a}\n"),
        ("two.aux", "\\bibstyle{s}\n\\bibdata{d}\n"),
    ]);
    assert_eq!(project.aux_files(&["one.tex", "./job.bbl"]), ["job.aux"]);
    let last = project.run();
    project.set("one.aux", "\\citation{b}\n");
    assert_eq!(project.need(&last), Need::Run);
}

#[test]
fn some_packages_write_several_bibliographies() {
    // As with the package chapterbib. The .aux files alone would look the same if both
    // commands were in one bibliography.
    let mut chapters = Project::new(&[
        ("job.aux", "\\@input{one.aux}\n\\@input{two.aux}\n"),
        ("one.aux", AUX),
        ("two.aux", AUX),
    ]);
    let asked = ["one.bbl", "two.bbl", "one.bbl"];
    assert_eq!(chapters.aux_files(&asked), ["one.aux", "two.aux"]);
    assert_eq!(chapters.aux_files(&["job.bbl"]), ["job.aux"]);
    chapters.set("two.aux", "\\relax\n");
    assert_eq!(chapters.aux_files(&asked), ["one.aux"]);
    // As with the package multibib.
    let lists = Project::new(&[("job.aux", AUX), ("extra.aux", AUX)]);
    let asked = ["job.bbl", "extra.bbl"];
    assert_eq!(lists.aux_files(&asked), ["job.aux", "extra.aux"]);
    // biblatex does not ask for the lists of its sections before it has the main one.
    assert_eq!(lists.aux_files(&asked[..1]), ["job.aux", "extra.aux"]);
}

#[test]
fn documents_without_a_bibliography_need_nothing() {
    let project = Project::new(&[("job.aux", "\\relax\n\\citation{a}\n")]);
    assert!(project.aux_files(&[]).is_empty());
    // The document reads its own list.
    assert!(project.aux_files(&["job.bbl", "list.bbl"]).is_empty());
}

#[test]
fn biber_writes_a_control_file() {
    assert!(uses_biber(&["job.aux", "job.bcf"]));
    assert!(!uses_biber(&["job.aux", "job-blx.bib"]));
}
