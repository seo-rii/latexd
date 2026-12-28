use tex_tokens::ControlSequenceInterner;
use tex_vm::{Vm, VmDiagnosticKind};

fn compile(preamble: &str, body: &str) -> String {
    let mut names = ControlSequenceInterner::new();
    let mut vm = Vm::new(&mut names);
    let start = vm.run_plain(preamble);
    assert!(start.diagnostics.is_empty(), "{:?}", start.diagnostics);
    assert!(start.output.trim().is_empty(), "{}", start.output);
    let snapshot = vm.snapshot();
    let clean = vm.run_plain(body);
    let mut restored = Vm::restore(&mut names, &snapshot);
    let replay = restored.run_plain(body);
    assert!(clean.diagnostics.is_empty(), "{:?}", clean.diagnostics);
    assert!(replay.diagnostics.is_empty(), "{:?}", replay.diagnostics);
    assert_eq!(clean.output, replay.output);
    clean.output.trim().to_owned()
}

#[test]
fn legacy_style_and_article_keep_their_math_and_list_formats() {
    for class in [
        r"\documentstyle{article}",
        r"\documentclass{iopart}",
        r"\documentclass{llncs}",
    ] {
        let output = compile(
            class,
            r"\setcounter{enumi}{2}\setcounter{enumii}{1}\renewcommand{\vec}[1]{v#1}\renewcommand{\k}[1]{K#1}\renewcommand{\>}{R}\renewcommand{\|}{L}\renewcommand{\bmod}{M}\renewcommand{\today}{Now}\renewcommand{\labelitemi}{*}[\thepage\labelitemi\labelenumi\labelenumii][\vec{x}\k{y}\>\|\bmod][\today]",
        );
        assert_eq!(output, "[1*2.(a)][vxKyRLM][Now]");
    }
}

#[test]
fn appendix_and_class_hooks_survive_restore() {
    let output = compile(
        r"\documentclass{article}\setcounter{section}{9}\setcounter{subsection}{2}\newcommand{\pacs}[1]{ID#1}\usepackage{graphicx}",
        r"\makeatletter\renewcommand{\Ginclude@graphics}[1]{G#1}\renewcommand{\abstract}[1]{A#1}\renewcommand{\l@section}[2]{#2#1}\renewcommand{\@toodeep}{D}[\thesubsection]\appendix\stepcounter{section}[\thesubsection][\@biblabel{n}\marginpar[L]{R}\l@section{1}{2}\@toodeep\pacs{9}\abstract{B}\Ginclude@graphics{3}]\makeatother",
    );
    assert_eq!(output, "[9.2][A.0][[n]R21DID9ABG3]");
}

#[test]
fn only_owners_supply_bibliography_physics_and_algorithm_commands() {
    for owner in [
        r"\documentclass{revtex4-1}",
        r"\documentclass{article}\usepackage{natbib}",
    ] {
        assert_eq!(
            compile(
                owner,
                r"\renewcommand{\bibpreamble}{B}\renewcommand{\bibnumfmt}[1]{(#1)}\renewcommand{\citenumfont}[1]{C#1}[\bibpreamble\bibnumfmt{\citenumfont{2}}]"
            ),
            "[B(C2)]"
        );
    }
    assert_eq!(
        compile(
            r"\documentclass{IEEEtran}\usepackage{algorithm2e,atlasphysics}",
            r"\renewcommand{\IEEEQED}{Q}\renewcommand{\ttbar}{T}\stepcounter{algocf}[\thealgocf\IEEEQED\ttbar][\KwIn{x}\KwOut{y}]",
        ),
        "[1QT][Input: x Output: y ]"
    );

    let mut names = ControlSequenceInterner::new();
    let mut vm = Vm::new(&mut names);
    vm.run_plain(r"\documentclass{article}\usepackage{amsmath}");
    for name in [
        "subfigure",
        "subref",
        "vr",
        "IEEEQED",
        "bibpreamble",
        "KwIn",
        "ttbar",
        "pacs",
        "nonexistent",
    ] {
        let out = vm.run_plain(&format!(r"\renewcommand{{\{name}}}{{wrong}}"));
        assert_eq!(out.diagnostics.len(), 1, "{name}: {:?}", out.diagnostics);
        assert_eq!(out.diagnostics[0].kind, VmDiagnosticKind::ExplicitError);
        assert_eq!(
            out.diagnostics[0].detail,
            format!(r"renewcommand \{name} undefined")
        );
    }
}

#[test]
fn a_mounted_figure_style_can_declare_its_own_reference_and_float_hooks() {
    let mut names = ControlSequenceInterner::new();
    let mut vm = Vm::new(&mut names);
    vm.mount_file("subfigure.sty", r"\newcommand{\subfigure}[1]{S#1}\newcommand{\subref}[1]{R#1}\renewcommand{\end@float}{F}\renewcommand{\end@dblfloat}{D}");
    let out = vm.run_plain(r"\documentclass{revtex4-1}\usepackage{amsmath,subfigure}\renewcommand{\vr}{V}\makeatletter[\vr\subfigure{1}\subref{2}\end@float\end@dblfloat]\makeatother");
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    assert_eq!(out.output.trim(), "[VS1R2FD]");
}
