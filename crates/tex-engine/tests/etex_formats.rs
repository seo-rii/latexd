//! What e-TeX keeps in a format file. The expected text comes from pdfTeX.

use std::path::Path;

use tex_engine::{Config, Engine, FileKind, Host, HostFile};

const FORMAT: &str = r"\catcode`\{=1 \catcode`\}=2 \font\tenrm=cmr10 \tenrm
\TeXXeTstate=1 \lastlinefit=300 \savinghyphcodes=1
\lccode`x=`a \lccode`b=`b \patterns{a1b}\lccode`x=0
\hyphenchar\tenrm=`\- \uchyph=1 \lefthyphenmin=1 \righthyphenmin=1
\clubpenalties 2 7 8 \clubpenalty=9
\setbox1\vbox{\marks3{a}\mark{b}\hbox{x}\penalty5\hbox{y}\marks3{c}}
\setbox2\hbox{\beginR b\endR}
\dump
";

const PROGRAM: &str = r"\message{(\the\TeXXeTstate, \the\lastlinefit)}
\setbox1\vsplit1 to 5pt \message{(\splitfirstmarks3, \splitbotmark, \splitbotmarks3)}
\showboxbreadth=100 \showboxdepth=2 \hbadness=10000 \showbox2
\hsize=9pt \hfuzz=100pt \pretolerance=-1 \tolerance=10000
\setbox1\vbox{\noindent xb\hskip0pt xb}\showbox1
\end
";

const SHOWN: &str = r"\vbox(5.0+0.0)x5.2778 []
> \box2=
\hbox(6.94444+0.0)x5.55557
.\beginR
.\tenrm b
.\endR
> \box1=
\vbox(18.19443+0.0)x9.0
.\hbox(6.94444+0.0)x9.0
..\tenrm x
..\tenrm b
..\glue(\rightskip) 0.0
.\penalty 7
.\glue(\lineskip) 0.0
.\hbox(4.30554+0.0)x9.0
..\tenrm x
..\discretionary
..\tenrm -
..\glue(\rightskip) 0.0
.\penalty 8
.\glue(\lineskip) 0.0
.\hbox(6.94444+0.0)x9.0
..\tenrm b
..\penalty 10000
..\glue(\parfillskip) 0.0
..\glue(\rightskip) 0.0
";

/// Finds one of the programs, or a bundled font.
struct Files(&'static str);

impl Host for Files {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tex-fonts/assets/classic/tfm");
        let data = match kind {
            FileKind::Tfm => std::fs::read(fonts.join(name)).ok()?,
            _ => self.0.as_bytes().to_vec(),
        };
        Some(HostFile {
            path: name.into(),
            data: data.into(),
        })
    }
}

#[test]
fn a_format_keeps_the_extensions() {
    let mut ini = Engine::initex(Config::default(), Some(Box::new(Files(FORMAT))));
    ini.run("first");
    let format = &ini.outputs["first.fmt"];
    let host = Box::new(Files(PROGRAM));
    let mut engine = Engine::from_format(Config::default(), Some(host), format).unwrap();
    engine.run("second");
    let log = String::from_utf8_lossy(&engine.log_file);
    // The direction of the text is a state of the run, not of the format.
    assert!(log.contains("(0, 300)"), "{log}");
    assert!(log.contains("(a, b, a)"), "{log}");
    let shown: String = log
        .lines()
        .filter(|line| line.starts_with(['>', '.', '\\']))
        .collect();
    assert_eq!(shown, SHOWN.replace('\n', ""), "{log}");
}

#[test]
fn unicode_format_restores_sparse_transition_lists_and_shared_references() {
    let config = Config {
        program: tex_engine::Program::XeTex,
        ..Config::default()
    };
    let input = r"\catcode123=1 \catcode125=2
\XeTeXinterchartoks 4095 1={start}
\toks2=\XeTeXinterchartoks 4095 1
\XeTeXinterchartoks 1 2=\toks2
\XeTeXinterchartoks 1 4095={end}
\XeTeXinterchartoks 4095 4095={boundary}
\XeTeXinterchartoks 4096 4096={high}
{\XeTeXinterchartoks 1 2={local}}
\dump";
    let mut ini = Engine::initex(config, Some(Box::new(Files(input))));
    ini.run("first");
    let format = &ini.outputs["first.fmt"];
    let job = r"\toks2={}
\XeTeXinterchartoks 4095 1={}
\message{[\the\XeTeXinterchartoks 1 2 / \the\XeTeXinterchartoks 1 4095 ]}
\message{[\the\XeTeXinterchartoks 4095 4095 / \the\XeTeXinterchartoks 4096 4096 ]}
\end";
    let mut engine =
        Engine::from_format(Config::default(), Some(Box::new(Files(job))), format).unwrap();
    engine.run("second");
    let log = String::from_utf8_lossy(&engine.log_file);
    assert_eq!(engine.history, 0, "{log}");
    assert!(log.contains("[start/ end]"), "{log}");
    assert!(log.contains("[boundary/ high]"), "{log}");
}

#[test]
fn unicode_format_restores_extended_families_and_adjacent_token_registers() {
    let config = Config {
        program: tex_engine::Program::XeTex,
        ..Config::default()
    };
    let input = r"\catcode123=1 \catcode125=2
\font\A=cmr10 \font\B=cmr7 \font\C=cmr5
\XeTeXinterchartoks 4096 4096={high}
\textfont16=\A \scriptfont255=\B \scriptscriptfont255=\C
{\textfont16=\nullfont \global\textfont255=\A}
\dump";
    let mut ini = Engine::initex(config, Some(Box::new(Files(input))));
    ini.run("first");
    let format = &ini.outputs["first.fmt"];
    let job = r"\message{[\the\XeTeXinterchartoks 4096 4096 / \the\textfont16]}
\message{[\the\textfont255 / \the\scriptfont255 / \the\scriptscriptfont255]}
\message{[\the\scriptfont0 / \the\scriptscriptfont16]}
\end";
    let mut engine =
        Engine::from_format(Config::default(), Some(Box::new(Files(job))), format).unwrap();
    engine.run("second");
    let log = String::from_utf8_lossy(&engine.log_file);
    assert_eq!(engine.history, 0, "{log}");
    assert!(log.contains(r"[high/ \A ]"), "{log}");
    assert!(log.contains(r"[\A / \B / \C ]"), "{log}");
    assert!(log.contains(r"[\nullfont / \nullfont ]"), "{log}");
}
