//! Compares incremental builds with independent cold builds of installed engines.
//!
//! Needs TeX Live: `cargo test -p tex-native-session -- --ignored`.

use std::{
    fs,
    time::{Duration, Instant},
};

use camino::{Utf8Path, Utf8PathBuf};
use tex_native_session::{
    BuildReport, Cancel, DocumentBuilder, DocumentConfig, DraftDocument, EngineKind, RunError,
    SourceFile, checkpoints_supported, diagnostics::Severity,
};

struct Project {
    directory: tempfile::TempDir,
    toplevel: Utf8PathBuf,
    builds: usize,
}

impl Project {
    fn new(toplevel: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("project")).unwrap();
        Self {
            directory,
            toplevel: toplevel.into(),
            builds: 0,
        }
    }

    fn root(&self) -> Utf8PathBuf {
        Utf8PathBuf::from_path_buf(self.directory.path().join("project")).unwrap()
    }

    fn write(&self, path: &str, contents: impl AsRef<[u8]>) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn replace(&self, path: &str, from: &str, to: &str) {
        let source = fs::read_to_string(self.root().join(path)).unwrap();
        assert!(source.contains(from), "{from:?} is not in {path}");
        self.write(path, source.replacen(from, to, 1));
    }

    fn sources(&self) -> Vec<SourceFile> {
        let mut sources = Vec::new();
        let mut directories = vec![Utf8PathBuf::new()];
        while let Some(directory) = directories.pop() {
            for entry in self.root().join(&directory).read_dir_utf8().unwrap() {
                let entry = entry.unwrap();
                let path = directory.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    directories.push(path);
                } else {
                    sources.push(SourceFile {
                        path,
                        source: entry.path().to_owned(),
                        hash: None,
                    });
                }
            }
        }
        sources
    }

    fn builder(
        &mut self,
        engine: EngineKind,
        configure: impl FnOnce(&mut DocumentConfig),
    ) -> DocumentBuilder {
        // It says why an engine cannot be used.
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_writer(std::io::stderr)
            .try_init();
        self.builds += 1;
        let workspace = self
            .directory
            .path()
            .join(format!("workspace-{}", self.builds));
        let mut config = DocumentConfig::new(
            Utf8PathBuf::from_path_buf(workspace).unwrap(),
            engine,
            self.toplevel.clone(),
        );
        config.epoch = Some(1_700_000_000);
        configure(&mut config);
        let builder = DocumentBuilder::new(config).unwrap();
        // Compared builds have to use the same engine.
        let checkpoints = builder.wait_for_checkpoints();
        let required = std::env::var_os("LATEXD_REQUIRE_CHECKPOINTS").is_some()
            && builder.config().limits.use_checkpoints;
        assert!(checkpoints || !required, "the engine cannot be used");
        builder
    }

    fn build(&self, builder: &mut DocumentBuilder) -> BuildReport {
        builder.build(&self.sources(), &Cancel::default()).unwrap()
    }

    /// Builds incrementally and cold, and requires the same document.
    fn check(&mut self, builder: &mut DocumentBuilder) -> BuildReport {
        self.check_with(builder, |_| {})
    }

    fn check_with(
        &mut self,
        builder: &mut DocumentBuilder,
        configure: impl FnOnce(&mut DocumentConfig),
    ) -> BuildReport {
        let report = self.build(builder);
        let engine = builder.config().engine;
        // Where processes cannot be copied, a build without checkpoints uses another engine.
        let use_checkpoints = checkpoints_supported() || builder.config().limits.use_checkpoints;
        let mut clean = self.builder(engine, |config| {
            configure(config);
            config.limits.use_checkpoints = use_checkpoints;
        });
        let clean = self.build(&mut clean);
        for report in [&report, &clean] {
            assert!(
                report.converged,
                "{:?} {:?} {:?}",
                report.passes, report.tools, report.messages
            );
        }
        assert_eq!(
            report.has_errors(),
            clean.has_errors(),
            "{:?}\nand in a clean build {:?}",
            report.messages,
            clean.messages
        );
        assert_eq!(report.inputs, clean.inputs);
        let [live, cold] = [&report, &clean].map(|report| {
            if engine == EngineKind::LatexDvips && !cfg!(target_os = "linux") {
                // There, Ghostscript writes the time in many forms.
                let pdf = fs::read(report.pdf.as_ref().expect("no PDF was produced")).unwrap();
                return page_contents(&pdf).join(&b'\n');
            }
            document_bytes(report)
        });
        if live != cold {
            if let Some(directory) = std::env::var_os("DIFFERENTIAL_KEEP") {
                let directory = std::path::PathBuf::from(directory);
                fs::write(directory.join("live.pdf"), &live).unwrap();
                fs::write(directory.join("clean.pdf"), &cold).unwrap();
            }
            let at = live.iter().zip(&cold).take_while(|(a, b)| a == b).count();
            let [live, cold] = [&live, &cold]
                .map(|bytes| bytes[at.saturating_sub(80)..bytes.len().min(at + 80)].escape_ascii());
            panic!("the incremental PDF differs from a clean build at {at}: {live} and {cold}");
        }
        report
    }
}

/// The PDF without its random identifier.
fn document_bytes(report: &BuildReport) -> Vec<u8> {
    let mut bytes = fs::read(report.pdf.as_ref().expect("no PDF was produced")).unwrap();
    while let Some(start) = bytes.windows(4).position(|window| window == b"/ID ") {
        let length = bytes[start..]
            .iter()
            .position(|byte| *byte == b']')
            .unwrap();
        bytes.drain(start..=start + length);
    }
    bytes
}

fn resumed(report: &BuildReport) -> bool {
    report.passes.iter().all(|pass| pass.resumed_ms > 0.0)
}

fn paragraphs(count: usize) -> String {
    (0..count)
        .map(|index| {
            format!(
                "Paragraph {index} explains $x_{{{index}}} = \\frac{{{index}}}{{y+1}}$ at some \
                 length, so that the lines of the page are broken by the engine itself.\n\n"
            )
        })
        .collect()
}

fn write_article(project: &Project, preamble: &str) {
    project.write(
        "main.tex",
        format!(
            "\\documentclass{{article}}\n{preamble}\n\\begin{{document}}\n\\tableofcontents\n\
             \\section{{First}}\\label{{first}}\n{}\n\\section{{Second}}\\label{{second}}\n\
             See \\ref{{first}} on page \\pageref{{last}}.\n{}\n\\label{{last}}\n\\end{{document}}\n",
            paragraphs(60),
            paragraphs(60)
        ),
    );
}

fn edits_match_clean_builds(engine: EngineKind, preamble: &str) {
    let mut project = Project::new("main.tex");
    write_article(&project, preamble);
    let mut builder = project.builder(engine, |_| {});
    project.check(&mut builder);

    project.replace(
        "main.tex",
        "Paragraph 40 explains",
        "Paragraph 40 now states",
    );
    let report = project.check(&mut builder);
    assert_eq!(resumed(&report), builder.wait_for_checkpoints());

    project.replace(
        "main.tex",
        "\\section{Second}",
        "\\section{Between}\\label{between}\n\\section{Second}",
    );
    let report = project.check(&mut builder);
    assert!(report.passes.len() > 1, "the numbering changed");

    let report = project.build(&mut builder);
    assert!(report.unchanged && report.passes.is_empty());

    // An undo brings the earlier build back, and later edits start from it.
    project.replace(
        "main.tex",
        "\\section{Between}\\label{between}\n\\section{Second}",
        "\\section{Second}",
    );
    let report = project.check(&mut builder);
    assert!(!report.unchanged && report.passes.is_empty());
    project.replace("main.tex", "Paragraph 50 explains", "Paragraph 50 tells");
    let report = project.check(&mut builder);
    assert_eq!(resumed(&report), builder.wait_for_checkpoints());
    assert_eq!(
        report.passes.len(),
        1,
        "the auxiliary files are those of the undo"
    );
}

#[test]
#[ignore = "requires installed pdflatex"]
fn pdflatex_edits_match_clean_builds() {
    edits_match_clean_builds(EngineKind::PdfLatex, "\\usepackage{amsmath}");
}

#[test]
#[ignore = "requires installed xelatex"]
fn xelatex_edits_match_clean_builds() {
    edits_match_clean_builds(EngineKind::XeLatex, "\\usepackage{fontspec}");
}

#[test]
#[ignore = "requires installed lualatex"]
fn lualatex_edits_match_clean_builds() {
    edits_match_clean_builds(EngineKind::LuaLatex, "\\usepackage{fontspec}");
}

fn fonts_of_the_system_are_found(engine: EngineKind) {
    let font = if cfg!(target_os = "linux") {
        "DejaVu Serif"
    } else {
        "Times New Roman"
    };
    let mut project = Project::new("main.tex");
    write_article(
        &project,
        &format!("\\usepackage{{fontspec}}\\setmainfont{{{font}}}"),
    );
    project.replace(
        "main.tex",
        "\\begin{document}",
        "\\begin{document}{\\bfseries Bold} and {\\itshape italic}.\n",
    );
    let mut builder = project.builder(engine, |_| {});
    let same_as_installed = |project: &mut Project, report: &BuildReport| {
        let mut installed = project.builder(engine, |config| {
            config.limits.use_checkpoints = false;
        });
        let installed = project.build(&mut installed);
        assert_eq!(report.has_errors(), installed.has_errors());
        let contents = |report: &BuildReport| page_contents(&document_bytes(report));
        assert!(contents(report) == contents(&installed), "other fonts");
    };
    let report = project.build(&mut builder);
    assert!(!report.has_errors(), "{:?}", report.messages);
    same_as_installed(&mut project, &report);

    project.replace("main.tex", "Paragraph 40 explains", "Paragraph 40 states");
    let report = project.build(&mut builder);
    assert_eq!(resumed(&report), builder.wait_for_checkpoints());
    same_as_installed(&mut project, &report);

    // Only the installed engine knows for sure that there is no such font.
    project.replace(
        "main.tex",
        "Paragraph 40 states",
        "\\IfFontExistsTF{No Such Font}{Yes}{No}, paragraph 40 states",
    );
    let report = project.build(&mut builder);
    assert!(!report.has_errors(), "{:?}", report.messages);
    same_as_installed(&mut project, &report);
}

#[test]
#[ignore = "requires installed xelatex"]
fn xelatex_finds_fonts_of_the_system() {
    fonts_of_the_system_are_found(EngineKind::XeLatex);
}

#[test]
#[ignore = "requires installed lualatex"]
fn lualatex_finds_fonts_of_the_system() {
    fonts_of_the_system_are_found(EngineKind::LuaLatex);
}

#[test]
#[ignore = "requires installed latex, dvips and ps2pdf"]
fn dvips_edits_match_clean_builds() {
    edits_match_clean_builds(EngineKind::LatexDvips, "\\usepackage{graphicx}");
}

/// TeX Live converts such figures even without shell escape.
fn postscript_figures_are_converted(engine: EngineKind) {
    let figure = |text: &str| {
        format!(
            "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 100 100 200 150\n%%EndComments\n\
             /Helvetica findfont 12 scalefont setfont 110 110 moveto ({text}) show\nshowpage\n"
        )
    };
    let mut project = Project::new("main.tex");
    // Otherwise the document tells when Ghostscript has converted each figure.
    let without_dates = "\\ifdefined\\pdfsuppressptexinfo\\pdfsuppressptexinfo=8 \\fi\n\
                         \\ifdefined\\pdfvariable\\pdfvariable suppressoptionalinfo 8 \\fi";
    write_article(
        &project,
        &format!("\\usepackage{{graphicx}}\n{without_dates}"),
    );
    project.replace(
        "main.tex",
        "\\begin{document}",
        "\\begin{document}\\includegraphics{figures/a.eps}\\includegraphics[width=5cm]{figures/b}\n",
    );
    project.write("figures/a.eps", figure("One"));
    project.write("figures/b.eps", figure("Two"));
    // It also continues between a figure and the end of its page.
    let mut builder = project.builder(engine, |config| {
        config.limits.checkpoint_interval = Duration::from_millis(1);
        config.limits.checkpoints = 200;
    });
    let report = project.check(&mut builder);
    assert!(!report.has_errors(), "{:?}", report.messages);
    let before = fs::read(report.pdf.unwrap()).unwrap();

    for paragraph in [1, 40] {
        let explains = format!("Paragraph {paragraph} explains");
        let states = format!("Paragraph {paragraph} states");
        project.replace("main.tex", &explains, &states);
        let report = project.check(&mut builder);
        assert_eq!(resumed(&report), builder.wait_for_checkpoints());
        project.replace("main.tex", &states, &explains);
    }

    // Two changes within a second.
    project.write("figures/b.eps", figure("Text"));
    assert!(!project.build(&mut builder).has_errors());
    project.write("figures/b.eps", figure("Another text"));
    let report = project.check(&mut builder);
    let after = fs::read(report.pdf.unwrap()).unwrap();
    assert!(page_contents(&before).len() == page_contents(&after).len());
    assert!(before != after, "the figure is the old one");
}

#[test]
#[ignore = "requires installed pdflatex, epstopdf and ghostscript"]
fn pdflatex_converts_postscript_figures() {
    postscript_figures_are_converted(EngineKind::PdfLatex);
}

#[test]
#[ignore = "requires installed xelatex and ghostscript"]
fn xelatex_converts_postscript_figures() {
    postscript_figures_are_converted(EngineKind::XeLatex);
}

#[test]
#[ignore = "requires installed lualatex, epstopdf and ghostscript"]
fn lualatex_converts_postscript_figures() {
    postscript_figures_are_converted(EngineKind::LuaLatex);
}

/// TeX changes what most commands and characters mean while it copies such a file. An engine that
/// continues there must not run what TeX does at its start.
#[test]
#[ignore = "requires installed pdflatex, xelatex, and lualatex"]
fn builds_continue_inside_of_a_file_in_the_document() {
    for engine in [
        EngineKind::PdfLatex,
        EngineKind::XeLatex,
        EngineKind::LuaLatex,
    ] {
        let mut project = Project::new("main.tex");
        let lines = (0..200).map(|line| format!("Line {line} of the file.\n"));
        project.write(
            "main.tex",
            format!(
                "\\begin{{filecontents*}}{{listing.txt}}\n{}\\end{{filecontents*}}\n\
                 \\documentclass{{article}}\n\\begin{{document}}\n{}\\input{{listing.txt}}\n\
                 \\end{{document}}\n",
                lines.collect::<String>(),
                paragraphs(5)
            ),
        );
        let mut builder = project.builder(engine, |config| {
            config.limits.checkpoint_interval = Duration::from_millis(1);
            config.limits.checkpoints = 200;
        });
        let checkpoints = builder.wait_for_checkpoints();
        project.check(&mut builder);
        for (from, to) in [
            ("{article}", "[11pt]{article}"),
            ("Line 150 of", "Line 151 of"),
            ("[11pt]{article}", "[12pt]{article}"),
        ] {
            project.replace("main.tex", from, to);
            let report = project.check(&mut builder);
            assert!(!report.has_errors(), "{:?}", report.messages);
            assert_eq!(resumed(&report), checkpoints);
        }
    }
}

/// Nothing tells which files a command reads.
fn commands_of_the_document_are_run(engine: EngineKind) {
    let (copy, append, remove, above) = if cfg!(windows) {
        ("copy /Y tables\\string\\\\", "type", "del", "..\\string\\")
    } else {
        ("cp tables/", "cat", "rm", "../")
    };
    let mut project = Project::new("main.tex");
    // The packages that color listings look for a program in this way, and remove what they have written.
    let preamble = format!(
        "\\makeatletter\\ifdefined\\ShellEscape\\else\\ifdefined\\directlua         \\def\\ShellEscape#1{{\\directlua{{os.execute(\"\\luaescapestring{{#1}}\")}}}}         \\else\\def\\ShellEscape#1{{\\immediate\\write18{{#1}}}}\\fi\\fi\\makeatother\n         \\ShellEscape{{echo found> \\jobname.flag}}         \\IfFileExists{{\\jobname.flag}}{{\\ShellEscape{{{remove} \\jobname.flag}}}}{{\\errmessage{{no commands}}}}\n         \\newwrite\\listing\\newcommand\\listed[1]{{\\immediate\\openout\\listing=\\jobname.lst          \\immediate\\write\\listing{{#1}}\\immediate\\closeout\\listing         \\ShellEscape{{{append} \\jobname.lst> listed-#1.txt}}\\input{{listed-#1.txt}}         \\ShellEscape{{{remove} \\jobname.lst}}}}"
    );
    write_article(&project, &preamble);
    let insert = |place: usize, text: &str| {
        let place = format!("Paragraph {place} explains");
        project.replace("main.tex", &place, &format!("{text}\n\n{place}"));
    };
    insert(
        20,
        &format!("\\ShellEscape{{{copy}numbers.txt copied.txt}}\\input{{copied.txt}}"),
    );
    let wait = |steps: usize| {
        format!(
            "\\begingroup\\count0=0 \\loop\\ifnum\\count0<{steps} \\advance\\count0 by 1 \\repeat\\endgroup"
        )
    };
    // It counts how often the engine comes by here.
    insert(
        5,
        &format!("\\ShellEscape{{echo here>> {above}passes.txt}}"),
    );
    insert(10, &wait(400_000));
    insert(30, "\\listed{first}");
    insert(50, "\\listed{second}");
    // After the last command, there is a checkpoint for the edit at the end.
    insert(55, &wait(200_000));
    project.write("tables/numbers.txt", "one two three\n");
    project.write("tables/readme.txt", "Nobody reads this.\n");

    let configure = |config: &mut DocumentConfig| {
        config.shell_escape = true;
        config.limits.checkpoint_interval = Duration::from_millis(1);
        config.limits.checkpoints = 200;
    };
    let mut builder = project.builder(engine, configure);
    let checkpoints = builder.wait_for_checkpoints();
    let counted = builder.workspace().with_file_name("passes.txt");
    let mut check = |project: &mut Project| {
        let passes = || fs::read_to_string(&counted).map_or(0, |text| text.lines().count());
        let before = passes();
        let report = project.build(&mut builder);
        let passes = passes() - before;
        assert!(report.converged, "{:?}", report.passes);
        let resumed = report.passes.first().map_or(0.0, |pass| pass.resumed_ms);
        // The clean build writes to the same file.
        let report = project.check_with(&mut builder, configure);
        assert!(!report.has_errors(), "{:?}", report.messages);
        (fs::read(report.pdf.unwrap()).unwrap(), resumed, passes)
    };
    let (before, _, passes) = check(&mut project);
    assert!(passes > 0);

    // The place of an edit decides where the build continues, in spite of all commands before it.
    for paragraph in [1, 25, 40, 59] {
        project.replace(
            "main.tex",
            &format!("Paragraph {paragraph} explains"),
            &format!("Paragraph {paragraph} states"),
        );
        let (_, resumed, passes) = check(&mut project);
        assert!(resumed > 0.0 || !checkpoints);
        assert!(
            (passes > 0) == (paragraph == 1) || !checkpoints,
            "paragraph {paragraph}: {passes} passes from its beginning, first from {resumed} ms"
        );
    }
    project.replace("main.tex", "\\listed{first}", "\\listed{another}");
    let (_, resumed, _) = check(&mut project);
    assert!(resumed > 0.0 || !checkpoints);

    // The document does not say that it depends on this file.
    project.write("tables/numbers.txt", "four five six\n");
    let (after, _, _) = check(&mut project);
    assert!(page_contents(&before) != page_contents(&after));

    // Without the permission, nothing runs.
    let mut restricted = project.builder(engine, |_| {});
    assert!(project.build(&mut restricted).has_errors());
}

#[test]
#[ignore = "requires installed pdflatex"]
fn pdflatex_runs_commands_if_allowed() {
    commands_of_the_document_are_run(EngineKind::PdfLatex);
}

#[test]
#[ignore = "requires installed xelatex"]
fn xelatex_runs_commands_if_allowed() {
    commands_of_the_document_are_run(EngineKind::XeLatex);
}

#[test]
#[ignore = "requires installed lualatex"]
fn lualatex_runs_commands_if_allowed() {
    commands_of_the_document_are_run(EngineKind::LuaLatex);
}

#[test]
#[ignore = "requires installed pdflatex"]
fn commands_can_print_a_part_of_the_document() {
    let print = if cfg!(windows) { "type" } else { "cat" };
    let mut project = Project::new("main.tex");
    write_article(&project, "");
    for paragraph in [10, 30] {
        let place = format!("Paragraph {paragraph} explains");
        let input = format!("\\input{{|\"{print} part-{paragraph}.txt\"}}\n\n{place}");
        project.replace("main.tex", &place, &input);
        let lines = (0..30).map(|line| format!("Line {line} of part {paragraph}.\n\n"));
        project.write(&format!("part-{paragraph}.txt"), lines.collect::<String>());
    }
    let configure = |config: &mut DocumentConfig| {
        config.shell_escape = true;
        config.limits.checkpoint_interval = Duration::from_millis(1);
        config.limits.checkpoints = 200;
    };
    let mut builder = project.builder(EngineKind::PdfLatex, configure);
    let checkpoints = builder.wait_for_checkpoints();
    project.check_with(&mut builder, configure);
    for (path, from, to) in [
        ("part-30.txt", "Line 15 of", "Line 16 of"),
        ("main.tex", "Paragraph 40 explains", "Paragraph 40 states"),
        ("part-10.txt", "Line 29 of", "Line 30 of"),
        ("part-30.txt", "Line 16 of", "Line 15 of"),
    ] {
        project.replace(path, from, to);
        let report = project.check_with(&mut builder, configure);
        assert!(!report.has_errors(), "{:?}", report.messages);
        assert_eq!(resumed(&report), checkpoints);
    }
}

#[test]
#[ignore = "requires installed pdflatex and makeindex"]
fn harmless_programs_can_make_files_that_are_missing_at_first() {
    let mut project = Project::new("main.tex");
    write_article(&project, "\\newwrite\\terms");
    // The first pass only finds out that there is no index.
    project.replace(
        "main.tex",
        "Paragraph 5 ",
        "\\InputIfFileExists{terms.out}{}{No index.}\n\nParagraph 5 ",
    );
    project.replace(
        "main.tex",
        "\\end{document}",
        "\\immediate\\openout\\terms=terms.in\n\
         \\immediate\\write\\terms{\\string\\indexentry{first term}{1}}\n\
         \\immediate\\closeout\\terms\n\\immediate\\write18{makeindex -o terms.out terms.in}\n\\end{document}",
    );
    let mut builder = project.builder(EngineKind::PdfLatex, |_| {});
    let checkpoints = builder.wait_for_checkpoints();
    for (from, to) in [
        ("Paragraph 50 explains", "Paragraph 50 states"),
        ("first term", "another term"),
        ("Paragraph 50 states", "Paragraph 50 explains"),
    ] {
        let report = project.check(&mut builder);
        assert!(!report.has_errors(), "{:?}", report.messages);
        let index = fs::read_to_string(builder.config().workspace.join("terms.out")).unwrap();
        assert!(index.contains("term, 1"), "{index}");
        let source = fs::read_to_string(project.root().join("main.tex")).unwrap();
        let transcript = String::from_utf8_lossy(
            &fs::read(builder.config().workspace.join("main.log")).unwrap(),
        )
        .into_owned();
        assert!(
            transcript.contains("(./terms.out"),
            "{source}\n{transcript}"
        );
        project.replace("main.tex", from, to);
    }
    assert_eq!(resumed(&project.check(&mut builder)), checkpoints);
}

#[test]
#[ignore = "requires installed pdflatex"]
fn commands_end_with_their_run() {
    let wait = if cfg!(windows) {
        "echo now> started.txt && ping -n 4 127.0.0.1 >nul && echo now> late.txt"
    } else {
        "echo now> started.txt && sleep 3 && echo now> late.txt"
    };
    let mut project = Project::new("main.tex");
    write_article(
        &project,
        &format!("\\immediate\\write18{{{}}}", wait.replace('&', "\\string&")),
    );
    let mut builder = project.builder(EngineKind::PdfLatex, |config| config.shell_escape = true);
    let folder = builder.config().workspace.clone();
    let cancel = Cancel::default();
    std::thread::scope(|scope| {
        let build = scope.spawn(|| builder.build(&project.sources(), &cancel));
        let deadline = Instant::now() + Duration::from_secs(60);
        while !folder.join("started.txt").exists() {
            assert!(Instant::now() < deadline, "the command does not run");
            std::thread::sleep(Duration::from_millis(5));
        }
        cancel.cancel();
        let start = Instant::now();
        assert!(matches!(build.join().unwrap(), Err(RunError::Cancelled)));
        assert!(start.elapsed() < Duration::from_secs(2));
    });
    std::thread::sleep(Duration::from_secs(4));
    assert!(!folder.join("late.txt").exists());
}

/// TeX Live has no outlines of this font, so another program draws it when it is first used.
#[test]
#[ignore = "requires installed pdflatex and metafont"]
fn fonts_are_drawn_when_they_are_needed() {
    let mut project = Project::new("main.tex");
    write_article(&project, "\\font\\drawn=ecrm1000 \\pdfmapline{-ecrm1000}");
    project.replace("main.tex", "Paragraph 3 ", "{\\drawn Paragraph} 3 ");
    let mut builder = project.builder(EngineKind::PdfLatex, |_| {});
    // Without this, the installed engine would run first and make the font.
    let checkpoints = builder.wait_for_checkpoints();
    let report = project.check(&mut builder);
    assert!(!report.has_errors(), "{:?}", report.messages);

    project.replace("main.tex", "Paragraph 40 explains", "Paragraph 40 states");
    let report = project.check(&mut builder);
    assert_eq!(resumed(&report), checkpoints);
}

/// The installed xdvipdfmx would convert all figures again after each edit.
#[test]
#[ignore = "requires installed xelatex, xdvipdfmx and Ghostscript"]
fn figures_are_converted_where_the_engine_runs() {
    let mut project = Project::new("main.tex");
    project.write("large.png", png(700, 500, TRANSPARENT));
    project.write(
        "my box.eps",
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 50 40\n%%EndComments\n\
         5 5 40 30 rectfill showpage\n",
    );
    project.write(
        "main.tex",
        "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\nFirst.\n\n\
         \\includegraphics[width=5cm]{large.png}\n\n\\includegraphics{{my box}.eps}\n\
         \\end{document}\n",
    );
    let mut builder = project.builder(EngineKind::XeLatex, |_| {});
    let in_this_process = builder.wait_for_checkpoints() && !checkpoints_supported();
    for edit in [None, Some(("First.", "Start.")), Some(("5cm", "6cm"))] {
        if let Some((from, to)) = edit {
            project.replace("main.tex", from, to);
        }
        let report = project.check(&mut builder);
        assert!(!report.has_errors(), "{:?}", report.messages);
        let converted = report.tools.last().unwrap();
        assert_eq!(converted.program, "xdvipdfmx");
        assert_eq!(converted.installed, !in_this_process);
        // The content of the figure.
        let pdf = document_bytes(&report);
        assert!(pdf.len() > 300_000);
        let document = lopdf::Document::load_mem(&pdf).unwrap();
        let forms = document.objects.values().filter(|object| {
            object.as_stream().is_ok_and(|stream| {
                stream
                    .dict
                    .get(b"Subtype")
                    .and_then(|kind| kind.as_name())
                    .ok()
                    == Some(b"Form")
            })
        });
        assert_eq!(forms.count(), 1);
    }
}

/// xdvipdfmx crashes with this figure when it is started like any other program.
#[test]
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[ignore = "requires installed xelatex and pdflatex"]
fn figures_with_large_object_streams_are_converted() {
    let mut project = Project::new("main.tex");
    let mut made = project.builder(EngineKind::PdfLatex, |_| {});
    project.write(
        "main.tex",
        "\\pdfobjcompresslevel=2 \\pdfminorversion=5\n\\documentclass{article}\n\\begin{document}\n\
         \\def\\long{0}\\def\\objects{}\n\
         \\count255=0 \\loop\\edef\\long{\\long\\space\\number\\count255 1234}\\advance\\count255 1 \
         \\ifnum\\count255<4000 \\repeat\n\
         \\count255=0 \\loop\\ifnum\\count255=\\numexpr(\\count255/10)*10\\relax\n\
         \\immediate\\pdfobj{[\\long]}\\else\\immediate\\pdfobj{12345}\\fi\n\
         \\edef\\objects{\\objects\\space\\the\\pdflastobj\\space0 R}\\advance\\count255 1 \
         \\ifnum\\count255<300 \\repeat\n\
         \\edef\\resources{/Numbers [\\objects]}\\pdfpageresources\\expandafter{\\resources}\n\
         Figure\n\\end{document}\n",
    );
    let figure = project.build(&mut made).pdf.unwrap();
    project.write("figure.pdf", fs::read(figure).unwrap());
    project.write(
        "main.tex",
        "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\n\
         \\includegraphics{figure.pdf}\n\\end{document}\n",
    );
    let mut builder = project.builder(EngineKind::XeLatex, |_| {});
    let report = project.build(&mut builder);
    assert!(report.pdf.is_some(), "{:?}", report.messages);
}

#[test]
#[ignore = "requires installed pdflatex and bibtex"]
fn included_files_and_bibliographies_are_followed() {
    let mut project = Project::new("paper/main.tex");
    project.write(
        "paper/main.tex",
        "\\documentclass{article}\n\\begin{document}\n\\include{parts/one}\n\
         \\include{parts/two}\n\\bibliographystyle{plain}\n\\bibliography{refs}\n\\end{document}\n",
    );
    project.write(
        "paper/parts/one.tex",
        format!("{}\\cite{{knuth}}\n", paragraphs(30)),
    );
    project.write("paper/parts/two.tex", paragraphs(30));
    project.write(
        "paper/refs.bib",
        "@book{knuth, author={Donald Knuth}, title={The TeXbook}, year=1984}\n\
         @book{lamport, author={Leslie Lamport}, title={LaTeX}, year=1986}\n",
    );
    let mut builder = project.builder(EngineKind::PdfLatex, |_| {});
    let report = project.check(&mut builder);
    assert!(report.inputs.contains(Utf8Path::new("paper/refs.bib")));
    assert!(!report.has_errors(), "{:?}", report.messages);

    project.replace("paper/refs.bib", "The TeXbook", "The METAFONTbook");
    let report = project.check(&mut builder);
    assert_eq!(report.tools.len(), 1);

    project.replace("paper/parts/two.tex", "Paragraph 3 ", "\\cite{lamport} ");
    let report = project.check(&mut builder);
    assert!(report.tools.iter().any(|tool| tool.program == "bibtex"));

    // An input that was missing appears, and disappears again.
    project.replace(
        "paper/main.tex",
        "\\include{parts/two}",
        "\\include{parts/three}",
    );
    project.check(&mut builder);
    project.write("paper/parts/three.tex", "Found.\n");
    let report = project.check(&mut builder);
    assert!(
        report
            .inputs
            .contains(Utf8Path::new("paper/parts/three.tex"))
    );
    fs::remove_file(project.root().join("paper/parts/three.tex")).unwrap();
    project.check(&mut builder);
}

/// RevTeX writes a database for its settings and for footnotes.
#[test]
#[ignore = "requires installed pdflatex and bibtex"]
fn finished_bibliographies_are_kept_without_their_databases() {
    let mut project = Project::new("main.tex");
    project.write(
        "main.tex",
        format!(
            "\\documentclass{{article}}\n\\newwrite\\notes\n\\immediate\\openout\\notes=mainNotes.bib\n\
             \\immediate\\write\\notes{{@misc{{note, title={{A note}}}}}}\n\\immediate\\closeout\\notes\n\
             \\begin{{document}}\n{}\\cite{{knuth,lamport,note}}\n\
             \\bibliographystyle{{plain}}\n\\bibliography{{mainNotes,refs}}\n\\end{{document}}\n",
            paragraphs(30)
        ),
    );
    let finished = "\\begin{thebibliography}{2}\n\\bibitem{knuth} Finished entry one.\n\
                    \\bibitem{lamport} Finished entry two.\n\\end{thebibliography}\n";
    project.write("main.bbl", finished);
    let mut builder = project.builder(EngineKind::PdfLatex, |_| {});
    let shown = |report: &BuildReport, text: &str| {
        let pdf = fs::read(report.pdf.as_ref().unwrap()).unwrap();
        let document = lopdf::Document::load_mem(&pdf).unwrap();
        let pages = document.get_pages().keys().copied().collect::<Vec<_>>();
        let letters = |text: &str| text.replace(char::is_whitespace, "");
        letters(&document.extract_text(&pages).unwrap()).contains(&letters(text))
    };
    let report = project.check(&mut builder);
    assert!(shown(&report, "Finished entry two"));
    project.replace("main.tex", "Paragraph 3 ", "Section 3 ");
    let report = project.check(&mut builder);
    assert!(shown(&report, "Finished entry two"));

    project.write(
        "refs.bib",
        "@book{knuth, author={Donald Knuth}, title={The TeXbook}, year=1984}\n",
    );
    let report = project.check(&mut builder);
    assert!(shown(&report, "The TeXbook") && !shown(&report, "Finished entry"));
    fs::remove_file(project.root().join("refs.bib")).unwrap();
    let report = project.check(&mut builder);
    assert!(shown(&report, "Finished entry two"));
}

#[test]
#[ignore = "requires installed pdflatex"]
fn errors_still_produce_a_document_and_are_repaired() {
    let mut project = Project::new("main.tex");
    write_article(&project, "");
    let mut builder = project.builder(EngineKind::PdfLatex, |_| {});
    project.build(&mut builder);

    project.replace(
        "main.tex",
        "Paragraph 50 explains",
        "\\undefinedcommand explains",
    );
    let report = project.check(&mut builder);
    let error = report
        .messages
        .iter()
        .find(|message| message.severity == Severity::Error)
        .expect("the error is reported");
    let source = fs::read_to_string(project.root().join("main.tex")).unwrap();
    let line = source
        .lines()
        .position(|line| line.contains("undefinedcommand"))
        .unwrap();
    assert_eq!(error.file.as_deref(), Some(Utf8Path::new("main.tex")));
    assert_eq!(error.line, Some(line as u32 + 1));

    project.replace(
        "main.tex",
        "\\undefinedcommand explains",
        "Paragraph 50 explains",
    );
    assert!(!project.check(&mut builder).has_errors());

    // Without any page there is no document, and the session survives that.
    project.replace("main.tex", "\\begin{document}", "\\begin{document}\\stop");
    let report = project.build(&mut builder);
    assert!(report.pdf.is_none());
    project.replace("main.tex", "\\begin{document}\\stop", "\\begin{document}");
    project.check(&mut builder);
}

#[test]
#[ignore = "requires installed lualatex"]
fn errors_in_pictures_of_metapost_do_not_stop_lualatex() {
    let mut project = Project::new("main.tex");
    write_article(
        &project,
        "\\newcommand\\metapost[1]{\\directlua{\
        local mp = mplib.new({ini_version = true}) \
        local status = mp:execute([[#1]]).status \
        texio.write_nl('Status ' .. status) tex.print('Status ' .. status)}}",
    );
    project.replace(
        "main.tex",
        "Paragraph 20",
        "\\metapost{show 1;} Paragraph 20",
    );
    let mut builder = project.builder(EngineKind::LuaLatex, |_| {});
    for (code, status) in [
        ("show 1;", "Status 0"),
        ("errmessage 1;", "Status 2"),
        ("numeric x; x = 1;", "Status 0"),
    ] {
        project.replace("main.tex", "show 1;", code);
        let report = project.check(&mut builder);
        assert!(report.pdf.is_some());
        let transcript = fs::read(builder.config().workspace.join("main.log")).unwrap();
        assert!(
            String::from_utf8_lossy(&transcript).contains(status),
            "{code}"
        );
        project.replace("main.tex", code, "show 1;");
    }
}

#[test]
#[ignore = "requires installed lualatex"]
fn lualatex_reads_archives() {
    // One file, `words.txt`.
    let archive = |checksum: &[u8], data: &[u8]| {
        let entry = [
            b"\x14\0\0\0\x08\0\0\0!\0",
            checksum,
            b"\n\0\0\0\x17\0\0\0\t\0\0\0",
        ]
        .concat();
        [
            b"PK\x03\x04".as_slice(),
            &entry,
            b"words.txt",
            data,
            b"PK\x01\x02\x14\x03",
            &entry,
            &[0; 14],
            b"words.txtPK\x05\x06\0\0\0\0\x01\0\x01\0\x37\0\0\0\x31\0\0\0\0\0",
        ]
        .concat()
    };
    let mut project = Project::new("main.tex");
    project.write("words.zip", archive(b"O|\xff\\", b"K\xcb,*.QHC'\x01"));
    write_article(
        &project,
        "\\newcommand\\words{\\directlua{\
        local archive = zip.open('words.zip') \
        local words = archive:open('words.txt'):read('*a') \
        texio.write_nl('Words: ' .. words) tex.print(words)}}",
    );
    project.replace("main.tex", "Paragraph 20", "\\words{} Paragraph 20");
    let mut builder = project.builder(EngineKind::LuaLatex, |_| {});
    for words in ["first first first first", "other other other other"] {
        let report = project.check(&mut builder);
        assert!(!report.has_errors(), "{:?}", report.messages);
        let log = fs::read(builder.config().workspace.join("main.log")).unwrap();
        let log = String::from_utf8_lossy(&log);
        assert!(log.contains(&format!("Words: {words}")), "{log}");
        project.write(
            "words.zip",
            archive(b"\xaf\xf1\x1e~", b"\xcb/\xc9H-R\xc8G'\x01"),
        );
    }
}

#[test]
#[ignore = "requires installed lualatex"]
fn lualatex_reads_lines_of_data() {
    let mut project = Project::new("main.tex");
    project.write("data/values.txt", "one\ntwo\n");
    write_article(
        &project,
        "\\newcommand\\values{\\directlua{for line in io.lines('data/values.txt') do tex.sprint(line, ' ') end}}",
    );
    project.replace("main.tex", "Paragraph 20", "\\values{} Paragraph 20");
    let mut builder = project.builder(EngineKind::LuaLatex, |_| {});
    let before = project.check(&mut builder);
    let before = fs::read(before.pdf.unwrap()).unwrap();
    project.write("data/values.txt", "one\nthree\n");
    let after = project.check(&mut builder);
    assert!(!after.passes.is_empty());
    let after = fs::read(after.pdf.unwrap()).unwrap();
    assert!(page_contents(&before) != page_contents(&after));
}

#[test]
#[ignore = "requires installed pdflatex"]
fn endless_documents_are_stopped_without_losing_the_session() {
    let mut project = Project::new("main.tex");
    write_article(&project, "");
    let mut builder = project.builder(EngineKind::PdfLatex, |config| {
        config.limits.run_timeout = Duration::from_secs(2);
    });
    project.build(&mut builder);
    project.replace("main.tex", "Paragraph 50 ", "\\loop\\iftrue\\repeat ");

    let cancel = Cancel::default();
    let sources = project.sources();
    let start = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            cancel.cancel();
        });
        let result = builder.build(&sources, &cancel);
        assert!(matches!(result, Err(RunError::Cancelled)), "{result:?}");
    });
    assert!(start.elapsed() < Duration::from_secs(1));

    let result = builder.build(&sources, &Cancel::default());
    assert!(matches!(result, Err(RunError::TimedOut)), "{result:?}");

    project.replace("main.tex", "\\loop\\iftrue\\repeat ", "Paragraph 50 never ");
    let report = project.check(&mut builder);
    assert_eq!(resumed(&report), builder.wait_for_checkpoints());
}

#[test]
#[ignore = "requires installed pdflatex"]
fn builds_without_checkpoints_give_the_same_document() {
    let mut project = Project::new("main.tex");
    write_article(&project, "\\usepackage{amsmath}");
    let mut builder = project.builder(EngineKind::PdfLatex, |config| {
        config.limits.use_checkpoints = false;
    });
    project.check(&mut builder);
    project.replace(
        "main.tex",
        "Paragraph 40 explains",
        "Paragraph 40 now states",
    );
    let report = project.check(&mut builder);
    assert!(!resumed(&report));
}

/// Pages that take a while each, with input lines inside common constructs.
fn slow_article(pages: usize, references: bool) -> String {
    let body = (0..pages)
        .map(|page| {
            let reference = if references {
                format!("See \\ref{{item-{}}}. ", (page + 1) % pages)
            } else {
                String::new()
            };
            format!(
                "\\work Page {page} begins. {reference}\n\n\\begin{{enumerate}}\n\\item\\label{{item-{page}}} One.\n\
                 \\item Two:\n\\begin{{minipage}}{{5cm}}\n\\work A box\n\nwith lines.\n\
                 \\end{{minipage}}\n\\end{{enumerate}}\n\\begin{{figure}}\n\\work\n\\centering\nA figure\n\
                 \\caption{{Number {page}}}\n\\end{{figure}}\n\\begin{{align}}\na &= {page}\\\\\n b &= 2\n\
                 \\end{{align}}\n\\begin{{tabular}}{{ll}}\nleft &\n\\work right\\\\\n\\end{{tabular}}\n\\newpage\n"
            )
        })
        .collect::<String>();
    format!(
        "\\documentclass{{article}}\n\\usepackage{{amsmath,hyperref}}\n\\newcount\\n\n\
         \\def\\work{{\\n=0 \\loop\\advance\\n by1 \\ifnum\\n<250000 \\repeat}}\n\
         \\begin{{document}}\n{body}\\end{{document}}\n"
    )
}

fn page_contents(pdf: &[u8]) -> Vec<Vec<u8>> {
    let document = lopdf::Document::load_mem(pdf).unwrap();
    document
        .get_pages()
        .values()
        .map(|page| document.get_page_content(*page))
        .collect()
}

fn build_with_drafts(
    project: &Project,
    builder: &mut DocumentBuilder,
) -> (Vec<Vec<Vec<u8>>>, BuildReport) {
    let mut drafts = Vec::new();
    let mut deliver = |draft: DraftDocument| {
        drafts.push(page_contents(&fs::read(&draft.pdf).unwrap()));
        fs::remove_file(draft.pdf).unwrap();
    };
    let report = builder
        .build_with_drafts(&project.sources(), Some(&mut deliver), &Cancel::default())
        .unwrap();
    (drafts, report)
}

fn drafts_show_finished_pages(engine: EngineKind) {
    let mut project = Project::new("main.tex");
    project.write("main.tex", slow_article(12, false));
    let mut builder = project.builder(engine, |_| {});
    if !builder.wait_for_checkpoints() {
        return;
    }
    let (cold, report) = build_with_drafts(&project, &mut builder);
    assert!(report.converged);
    assert!(!cold.is_empty(), "a slow first build shows its first pages");

    let mut edit = |from: &str, to: &str| {
        project.replace("main.tex", from, to);
        let (drafts, report) = build_with_drafts(&project, &mut builder);
        assert!(report.converged && resumed(&report));
        let last = page_contents(&fs::read(report.pdf.as_ref().unwrap()).unwrap());
        assert_eq!(last.len(), 12);
        (drafts, last)
    };
    let (mut drafts, mut last) = edit("Page 2 begins", "Page two begins");
    if drafts.len() < 2 {
        // On a busy machine, the engine can be faster than its drafts.
        (drafts, last) = edit("Page two begins", "Page 2 begins again");
    }
    assert!(drafts.len() >= 2, "only {} drafts were made", drafts.len());
    for draft in &drafts {
        assert!(
            draft[..] == last[..draft.len()],
            "a draft page changed later"
        );
    }
    let edited = drafts.iter().map(Vec::len).find(|pages| *pages >= 3);
    assert!(
        edited.is_some_and(|pages| pages < 8),
        "the third page, which was edited, is not shown early: {edited:?}"
    );
    // Drafts leave no trace in the document itself.
    project.check(&mut builder);

    // Without an edit there is nothing to show early.
    let (drafts, report) = build_with_drafts(&project, &mut builder);
    assert!(drafts.is_empty() && report.unchanged);
}

fn wait_for_recording(builder: &mut DocumentBuilder) {
    let start = Instant::now();
    while builder.is_recording() {
        assert!(start.elapsed() < Duration::from_secs(60), "never recorded");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Builds, and returns which pages show earlier pictures in the last draft that has all pages. The
/// text of a draft is that of the document.
fn complete_draft(project: &Project, builder: &mut DocumentBuilder) -> Option<Vec<usize>> {
    let mut complete = None;
    let mut deliver = |draft: DraftDocument| {
        if draft.complete {
            complete = Some(fs::read(&draft.pdf).unwrap());
        }
        fs::remove_file(draft.pdf).unwrap();
    };
    let report = builder
        .build_with_drafts(&project.sources(), Some(&mut deliver), &Cancel::default())
        .unwrap();
    assert!(report.converged && report.passes.len() == 1);
    let draft = page_contents(&complete?);
    let last = page_contents(&fs::read(report.pdf.unwrap()).unwrap());
    assert_eq!((draft.len(), last.len()), (5, 5));
    for page in [0, 2, 4] {
        assert!(draft[page] == last[page], "page {page} differs");
    }
    let shows_image = |page: &usize| String::from_utf8_lossy(&draft[*page]).contains(" Do");
    Some([1, 3].into_iter().filter(shows_image).collect())
}

/// Pages behind slow pictures come early, because a draft shows the pictures of an earlier build.
fn drafts_show_earlier_pictures(engine: EngineKind) {
    let picture = |colour: &str| {
        format!(
            "\\begin{{figure}}\n\\centering\n\\begin{{tikzpicture}}\n\
             \\foreach \\i in {{1,...,1500}} {{\n\\draw[{colour}] (0,0) -- (\\i pt/15,1);\n}}\n\
             \\end{{tikzpicture}}\n\\caption{{Many lines}}\n\\end{{figure}}\n"
        )
    };
    let mut project = Project::new("main.tex");
    project.write(
        "main.tex",
        format!(
            "\\documentclass{{article}}\n\\usepackage{{tikz}}\n\\begin{{document}}\n\
             First page.\n\\clearpage\n{}\\clearpage\nThird page.\n\\clearpage\n{}\
             \\clearpage\nLast page.\n\\end{{document}}\n",
            picture("red"),
            picture("blue")
        ),
    );
    let mut builder = project.builder(engine, |_| {});
    if !builder.wait_for_checkpoints() {
        return;
    }
    build_with_drafts(&project, &mut builder);
    wait_for_recording(&mut builder);

    project.replace("main.tex", "First page", "Page one");
    assert_eq!(complete_draft(&project, &mut builder), Some(vec![1, 3]));
    // The document itself is typeset without them.
    project.check(&mut builder);
    assert!(!builder.is_recording(), "nothing new is slow");

    // A changed picture is typeset once and is then known, too.
    project.replace("main.tex", "[blue]", "[green]");
    let shown = complete_draft(&project, &mut builder);
    assert!(shown.is_none_or(|pages| !pages.contains(&3)));
    wait_for_recording(&mut builder);
    project.replace("main.tex", "Page one", "Page number one");
    assert_eq!(complete_draft(&project, &mut builder), Some(vec![1, 3]));

    // The preamble can change every picture.
    project.replace(
        "main.tex",
        "\\usepackage{tikz}",
        "\\usepackage{tikz}\\tikzset{every picture/.style={scale=2}}",
    );
    assert_eq!(complete_draft(&project, &mut builder), None);
    project.check(&mut builder);
}

#[test]
#[ignore = "requires installed xelatex"]
fn xelatex_drafts_show_earlier_pictures() {
    drafts_show_earlier_pictures(EngineKind::XeLatex);
}

#[test]
#[ignore = "requires installed lualatex"]
fn lualatex_drafts_show_earlier_pictures() {
    drafts_show_earlier_pictures(EngineKind::LuaLatex);
}

#[test]
#[ignore = "requires installed pdflatex"]
fn pdflatex_drafts_show_earlier_pictures() {
    drafts_show_earlier_pictures(EngineKind::PdfLatex);
}

#[test]
#[ignore = "requires installed xelatex"]
fn xelatex_drafts_show_finished_pages() {
    drafts_show_finished_pages(EngineKind::XeLatex);
}

#[test]
#[ignore = "requires installed latex, dvips and ps2pdf"]
fn dvips_drafts_show_finished_pages() {
    drafts_show_finished_pages(EngineKind::LatexDvips);
}

#[test]
#[ignore = "requires installed pdflatex"]
fn pdflatex_drafts_show_finished_pages() {
    drafts_show_finished_pages(EngineKind::PdfLatex);
}

#[test]
#[ignore = "requires installed lualatex"]
fn lualatex_drafts_show_finished_pages() {
    drafts_show_finished_pages(EngineKind::LuaLatex);
}

#[test]
#[ignore = "requires installed pdflatex"]
fn drafts_show_new_references_before_the_second_pass_ends() {
    let mut project = Project::new("main.tex");
    project.write("main.tex", slow_article(12, true));
    let mut builder = project.builder(EngineKind::PdfLatex, |_| {});
    if !builder.wait_for_checkpoints() {
        return;
    }
    assert!(build_with_drafts(&project, &mut builder).1.converged);

    // The second page refers to an item near the end, which gets another number.
    let source = "Page 1 begins. See \\ref{item-2}";
    project.replace("main.tex", source, "Page 1 begins. See \\ref{item-11}");
    assert!(build_with_drafts(&project, &mut builder).1.converged);
    project.replace(
        "main.tex",
        "\\item\\label{item-11}",
        "\\item New.\n\\item\\label{item-11}",
    );
    let (drafts, report) = build_with_drafts(&project, &mut builder);
    assert!(report.converged && report.passes.len() == 2);
    let last = page_contents(&fs::read(report.pdf.as_ref().unwrap()).unwrap());
    let first_pass = drafts.iter().position(|draft| draft.len() == 12);
    let first_pass = first_pass.expect("the result of the first pass is shown");
    assert!(drafts[first_pass][11] == last[11] && drafts[first_pass][1] != last[1]);
    let second_pass = &drafts[first_pass + 1..];
    assert!(!second_pass.is_empty(), "the second pass made no draft");
    for draft in second_pass {
        assert!(draft.len() < 12 && draft[..] == last[..draft.len()]);
    }
    assert!(second_pass.iter().any(|draft| draft.len() >= 2));
    project.check(&mut builder);
}

#[test]
#[ignore = "requires installed pdflatex"]
fn drafts_do_not_run_class_code_for_the_end_of_a_document() {
    let mut project = Project::new("main.tex");
    // REVTeX and AASTeX read the rest of `\enddocument` from this hook.
    let source = slow_article(12, false).replace(
        "\\begin{document}",
        "\\makeatletter\\def\\ahead#1\\@checkend#2{#1\\@checkend{#2}}\\makeatother\n\
         \\AddToHook{enddocument}{\\ahead}\n\\begin{document}",
    );
    project.write("main.tex", source);
    let mut builder = project.builder(EngineKind::PdfLatex, |_| {});
    if !builder.wait_for_checkpoints() {
        return;
    }
    let (drafts, report) = build_with_drafts(&project, &mut builder);
    assert!(report.converged);
    assert!(!drafts.is_empty());
}

#[test]
#[ignore = "requires installed pdflatex"]
fn an_edited_page_is_shown_before_the_next_one_is_finished() {
    let mut project = Project::new("main.tex");
    let slow_page = "\\work\n".repeat(30);
    project.write(
        "main.tex",
        slow_article(0, false).replace(
            "\\end{document}",
            &format!(
                "\\work Before.\n\nEdited here.\n\\newpage\n{slow_page}After.\n\\end{{document}}"
            ),
        ),
    );
    let mut builder = project.builder(EngineKind::PdfLatex, |_| {});
    if !builder.wait_for_checkpoints() {
        return;
    }
    build_with_drafts(&project, &mut builder);

    project.replace("main.tex", "Edited here", "Changed here");
    let (drafts, report) = build_with_drafts(&project, &mut builder);
    assert!(report.converged && resumed(&report));
    let last = page_contents(&fs::read(report.pdf.as_ref().unwrap()).unwrap());
    assert_eq!(last.len(), 2);
    assert_eq!(drafts, [last[..1].to_vec()]);
}

#[test]
#[ignore = "requires installed pdflatex and makeindex"]
fn the_index_follows_the_text() {
    for use_checkpoints in [true, false] {
        let mut project = Project::new("main.tex");
        write_article(&project, "\\usepackage{makeidx}\\makeindex");
        project.replace(
            "main.tex",
            "\\end{document}",
            "\\printindex\n\\end{document}",
        );
        project.replace("main.tex", "Paragraph 20", "\\index{first}Paragraph 20");
        let mut builder = project.builder(EngineKind::PdfLatex, |config| {
            config.limits.use_checkpoints = use_checkpoints;
        });
        let index = |builder: &DocumentBuilder| {
            fs::read_to_string(builder.config().workspace.join("main.ind")).unwrap()
        };
        let report = project.build(&mut builder);
        assert!(report.converged && !report.has_errors());
        assert!(index(&builder).contains("first"));
        project.replace("main.tex", "\\index{first}", "\\index{second}");
        assert!(project.build(&mut builder).converged);
        assert!(index(&builder).contains("second") && !index(&builder).contains("first"));
        let log = fs::read(builder.config().workspace.join("main.log")).unwrap();
        assert!(String::from_utf8_lossy(&log).contains("(./main.ind"));
    }
}

#[test]
#[ignore = "requires installed pdflatex"]
fn slow_passes_are_shown_before_references_settle() {
    for use_checkpoints in [true, false] {
        let mut project = Project::new("main.tex");
        project.write("main.tex", slow_article(6, true));
        let mut builder = project.builder(EngineKind::PdfLatex, |config| {
            config.limits.use_checkpoints = use_checkpoints;
        });
        let (drafts, report) = build_with_drafts(&project, &mut builder);
        assert!(report.converged && report.passes.len() >= 2);
        // The complete first pass, in which references are still unknown.
        let last = page_contents(&fs::read(report.pdf.as_ref().unwrap()).unwrap());
        assert!(
            drafts
                .iter()
                .any(|draft| draft.len() == last.len() && *draft != last)
        );
    }
}

#[test]
#[ignore = "requires installed pdflatex"]
fn later_edits_continue_from_checkpoints_of_continued_runs() {
    let mut project = Project::new("main.tex");
    project.write("main.tex", slow_article(8, false));
    let mut builder = project.builder(EngineKind::PdfLatex, |_| {});
    if !builder.wait_for_checkpoints() {
        return;
    }
    project.build(&mut builder);
    let mut place = |page: u32| {
        let text = format!("Page {page} begins");
        project.replace("main.tex", &text, &text.replace("begins", "starts"));
        project.check(&mut builder).passes[0].resumed_ms
    };
    // Everything behind the second page has only been typeset by a process that continued there.
    let second = place(2);
    assert!(place(7) > second * 1.5, "{second}");
}

#[test]
#[ignore = "requires installed pdflatex"]
fn checkpoints_stay_within_the_memory_limit() {
    let mut project = Project::new("main.tex");
    project.write("main.tex", slow_article(12, false));
    let mut free = project.builder(EngineKind::PdfLatex, |_| {});
    if !free.wait_for_checkpoints() {
        return;
    }
    project.build(&mut free);
    let mut builder = project.builder(EngineKind::PdfLatex, |config| {
        config.limits.checkpoint_bytes = 1 << 20;
    });
    project.build(&mut builder);
    let start = Instant::now();
    while builder.checkpoint_count() > 1 && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(builder.checkpoint_count(), 1);
    assert!(free.checkpoint_count() > 1);
    project.replace("main.tex", "Page 7 begins", "Page 7 starts");
    project.check(&mut builder);
}

/// Which pixels a PNG file has and how they are stored.
#[derive(Clone, Copy)]
struct PngKind {
    color_type: u8,
    depth: u8,
    interlaced: bool,
    chunk: Option<(&'static [u8; 4], &'static [u8])>,
}

const TRANSPARENT: PngKind = PngKind {
    color_type: 6,
    depth: 8,
    interlaced: false,
    chunk: None,
};

/// A PNG file that the engines have to unpack, with stored blocks for the data.
fn png(width: usize, height: usize, kind: PngKind) -> Vec<u8> {
    fn crc(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0, |sum, byte| {
            (0..8).fold(sum ^ u32::from(*byte), |sum, _| {
                (sum >> 1) ^ (0xedb8_8320 * (sum & 1))
            })
        })
    }
    let channels = [1, 0, 3, 1, 2, 0, 4][usize::from(kind.color_type)];
    let mut noise = 1_u32;
    let mut samples = Vec::new();
    for y in 0..height {
        for x in 0..width {
            noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let pixel = [
                x as u8,
                y as u8,
                (noise >> 24) as u8 & 15,
                (x * 255 / width) as u8,
            ];
            // The last channel is the transparency, if there is any.
            for channel in 4 - channels..4 {
                let channel = if channels == 3 { channel - 1 } else { channel };
                samples.push(pixel[channel]);
                samples.extend(vec![pixel[2]; usize::from(kind.depth / 8 - 1)]);
            }
        }
    }
    let size = channels * usize::from(kind.depth / 8);
    let order: &[(usize, usize, usize, usize)] = if kind.interlaced {
        &[
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ]
    } else {
        &[(0, 0, 1, 1)]
    };
    let mut pixels = Vec::new();
    for (left, top, right, down) in order {
        for y in (*top..height).step_by(*down) {
            pixels.push(0);
            for x in (*left..width).step_by(*right) {
                let at = (y * width + x) * size;
                pixels.extend(&samples[at..at + size]);
            }
        }
    }
    let (low, high) = pixels.iter().fold((1_u32, 0_u32), |(low, high), byte| {
        let low = (low + u32::from(*byte)) % 65_521;
        (low, (high + low) % 65_521)
    });
    let mut stored = vec![0x78, 0x01];
    let mut blocks = pixels.chunks(65_535).peekable();
    while let Some(block) = blocks.next() {
        let length = block.len() as u16;
        stored.push(u8::from(blocks.peek().is_none()));
        stored.extend(length.to_le_bytes());
        stored.extend((!length).to_le_bytes());
        stored.extend(block);
    }
    stored.extend((high << 16 | low).to_be_bytes());
    let mut header = [(width as u32).to_be_bytes(), (height as u32).to_be_bytes()].concat();
    header.extend([kind.depth, kind.color_type, 0, 0, kind.interlaced.into()]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunks = vec![(b"IHDR", header)];
    chunks.extend(kind.chunk.map(|(name, data)| (name, data.to_vec())));
    chunks.extend([(b"IDAT", stored), (b"IEND", Vec::new())]);
    for (name, data) in chunks {
        png.extend((data.len() as u32).to_be_bytes());
        let chunk = [name.as_slice(), &data].concat();
        png.extend(&chunk);
        png.extend(crc(&chunk).to_be_bytes());
    }
    png
}

#[test]
#[ignore = "needs TeX Live"]
fn images_that_are_not_compressed_again_are_those_of_the_plain_engine() {
    let mut project = Project::new("main.tex");
    project.write("large.png", png(700, 500, TRANSPARENT));
    project.write("other.png", png(500, 700, TRANSPARENT));
    project.write(
        "main.tex",
        "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\nFirst.\n\n\
         \\includegraphics[width=5cm]{large}\n\n\\includegraphics[width=4cm]{other}\n\n\
         \\newpage Last.\n\\end{document}\n",
    );
    let mut builder = project.builder(EngineKind::PdfLatex, |_| {});
    for edit in [None, Some(("First.", "Start.")), Some(("5cm", "6cm"))] {
        if let Some((from, to)) = edit {
            project.replace("main.tex", from, to);
        }
        let report = project.check(&mut builder);
        assert!(document_bytes(&report).len() > 500_000);
        if checkpoints_supported() {
            let mut plain = project.builder(EngineKind::PdfLatex, |config| {
                config.limits.use_checkpoints = false;
            });
            let plain = project.build(&mut plain);
            assert!(document_bytes(&report) == document_bytes(&plain));
        }
    }
    project.write("large.png", png(701, 500, TRANSPARENT));
    project.check(&mut builder);
}

/// Pixels of a known file are not unpacked again, whatever their format.
#[test]
#[ignore = "needs TeX Live"]
fn png_files_are_placed_like_the_plain_engine_does() {
    const PALETTE: [u8; 768] = {
        let mut colors = [0; 768];
        let mut at = 0;
        while at < 768 {
            colors[at] = (at * 7 % 256) as u8;
            at += 1;
        }
        colors
    };
    let kinds = [
        TRANSPARENT,
        PngKind {
            interlaced: true,
            ..TRANSPARENT
        },
        PngKind {
            depth: 16,
            ..TRANSPARENT
        },
        PngKind {
            color_type: 4,
            ..TRANSPARENT
        },
        PngKind {
            color_type: 4,
            depth: 16,
            ..TRANSPARENT
        },
        // Without these chunks the engine copies the compressed data.
        PngKind {
            color_type: 0,
            chunk: Some((b"gAMA", &[0, 0, 0x80, 0])),
            ..TRANSPARENT
        },
        PngKind {
            color_type: 2,
            chunk: Some((b"gAMA", &[0, 0, 0x80, 0])),
            ..TRANSPARENT
        },
        PngKind {
            color_type: 2,
            chunk: Some((b"tRNS", &[0, 1, 0, 1, 0, 1])),
            ..TRANSPARENT
        },
        PngKind {
            color_type: 3,
            chunk: Some((b"PLTE", &PALETTE)),
            ..TRANSPARENT
        },
        // Only copied.
        PngKind {
            color_type: 2,
            ..TRANSPARENT
        },
    ];
    let images: String = (0..kinds.len())
        .map(|index| format!("Image {index}.\n\n\\includegraphics[width=5cm]{{image{index}}}\n\n"))
        .collect();
    let gamma = "\\pdfimageapplygamma=1 \\pdfgamma=1800 ";
    let cases = [
        (EngineKind::PdfLatex, ""),
        (EngineKind::PdfLatex, gamma),
        (EngineKind::PdfLatex, "\\pdfminorversion=3 "),
        (EngineKind::PdfLatex, "\\pdfcompresslevel=0 "),
        (EngineKind::LuaLatex, ""),
    ];
    std::thread::scope(|scope| {
        for (engine, setting) in cases {
            let (kinds, images) = (&kinds, &images);
            scope.spawn(move || {
                let mut project = Project::new("main.tex");
                for (index, kind) in kinds.iter().enumerate() {
                    project.write(&format!("image{index}.png"), png(600, 450, *kind));
                }
                project.write(
                    "main.tex",
                    format!(
                        "\\documentclass{{article}}\n\\usepackage{{graphicx}}\n{setting}\n\
                         \\begin{{document}}\nFirst.\n\n{images}\n\\end{{document}}\n"
                    ),
                );
                let mut builder = project.builder(engine, |_| {});
                for edit in [
                    None,
                    Some(("First.", "Start.")),
                    Some(("Image 6.", "Figure 6.")),
                ] {
                    if let Some((from, to)) = edit {
                        project.replace("main.tex", from, to);
                    }
                    let report = project.check(&mut builder);
                    if !checkpoints_supported() {
                        continue;
                    }
                    let mut plain = project.builder(engine, |config| {
                        config.limits.use_checkpoints = false;
                    });
                    let plain = project.build(&mut plain);
                    assert!(
                        document_bytes(&report) == document_bytes(&plain),
                        "{setting}"
                    );
                }
            });
        }
    });
}
