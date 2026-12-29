//! XeTeX pictures with locally generated inputs. No fonts or TeX installation needed.

#![cfg(feature = "opentype")]

use std::sync::Arc;

use tex_engine::pdf::writer::PdfWriter;
use tex_engine::texmf::{NativeHost, Texmf};
use tex_engine::{Config, Engine, FileKind, Program};

fn two_pages() -> Vec<u8> {
    let mut writer = PdfWriter::new(6, false, (1, 4), Default::default());
    let pages = writer.reserve();
    let contents = writer.add_stream("", b"0.4 g 0 0 100 120 re f".to_vec());
    let page = |boxes: &str| {
        format!(
            "<< /Type /Page /Parent {pages} 0 R /Contents {contents} 0 R /Resources <<>> {boxes} >>"
        )
    };
    let first = writer.add(page(
        "/MediaBox [0 0 100 60] /CropBox [10 10 90 50] \
        /BleedBox [5 5 95 55] /TrimBox [20 20 80 40] /ArtBox [30 25 70 35]",
    ));
    let second = writer.add(page("/MediaBox [10 20 70 120]"));
    writer.set(
        pages,
        format!("<< /Type /Pages /Kids [{first} 0 R {second} 0 R] /Count 2 >>"),
    );
    let root = writer.add(format!("<< /Type /Catalog /Pages {pages} 0 R >>"));
    writer.finish(&format!("/Root {root} 0 R"))
}

fn run(text: &str, xdv: bool) -> Box<Engine> {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let bitmap = image::RgbImage::new(40, 20);
    bitmap.save(dir.join("s.png")).unwrap();
    bitmap.save(dir.join("two words.jpg")).unwrap();
    std::fs::write(dir.join("box.pdf"), two_pages()).unwrap();
    let preamble = r"\catcode123=1 \catcode125=2 \catcode35=6 \scrollmode
\immediate\openout1=answers.txt
\def\W{\immediate\write1}
\def\size#1{\setbox0=\hbox{#1}\W{\number\wd0,\number\ht0,\number\dp0}\shipout\box0}
";
    std::fs::write(dir.join("picture.tex"), preamble.to_owned() + text).unwrap();
    let host = NativeHost::new(dir, Arc::new(Texmf::open([dir.join("texmf")])));
    let mut engine = Engine::initex(
        Config {
            program: Program::XeTex,
            ini: true,
            xdv,
            ..Config::default()
        },
        Some(Box::new(host)),
    );
    engine.run("picture.tex");
    engine
}

fn check(engine: &Engine, lines: &[&str]) {
    let log = String::from_utf8_lossy(&engine.log_file);
    assert_eq!(engine.history, 0, "{log}");
    let text = std::str::from_utf8(&engine.outputs["answers.txt"]).unwrap();
    assert_eq!(text.lines().collect::<Vec<_>>(), lines, "{log}");
}

fn special_count(engine: &Engine, text: &str) -> usize {
    let mut bytes = vec![239, u8::try_from(text.len()).unwrap()];
    bytes.extend_from_slice(text.as_bytes());
    engine
        .ship
        .dvi
        .windows(bytes.len())
        .filter(|w| *w == bytes)
        .count()
}

#[test]
fn a_page_number_is_resolved_for_the_size_but_preserved_for_the_driver() {
    let e = run(
        r#"
\W{\the\XeTeXpdfpagecount "box.pdf" ,\the\XeTeXpdfpagecount s.png ,\number\XeTeXpdfpagecount missing.pdf }
\size{\XeTeXpdffile box.pdf }
\size{\XeTeXpdffile box.pdf page -1 }
\size{\XeTeXpdffile box.pdf page 3 }
\size{\XeTeXpdffile box.pdf page -2 media }
\size{\XeTeXpdffile box.pdf page 1 crop width 30pt rotated 20}
\size{\XeTeXpdffile box.pdf bleed }
\size{\XeTeXpdffile box.pdf trim }
\size{\XeTeXpdffile box.pdf page 1 art scaled 2000}
\end"#,
        true,
    );
    check(
        &e,
        &[
            "2,0,0",
            "5262541,2631270,0",
            "3946905,6578176,0",
            "3946905,6578176,0",
            "6578176,3946906,0",
            "2183730,1596194,0",
            "5920359,3289088,0",
            "3946906,1315635,0",
            "5262541,1315635,0",
        ],
    );
    for suffix in [
        "1.0 0.0 0.0 1.0 -9.96263 -9.96263 page 0",
        "1.0 0.0 0.0 1.0 -9.96263 -19.92526 page -1",
        "1.0 0.0 0.0 1.0 -9.96263 -19.92526 page 3",
        "0.35107 0.12778 -0.12776 0.35107 1.99252 -3.98505 page 1 pagebox cropbox",
        "2.0 0.0 0.0 2.0 -59.77582 -49.81319 page 1 pagebox artbox",
    ] {
        let special = format!("pdf:image matrix {suffix} (./box.pdf)");
        assert_eq!(special_count(&e, &special), 1, "{special}");
    }
    assert!(
        e.reads
            .iter()
            .any(|r| r.kind == FileKind::Image && r.name == "missing.pdf" && r.data.is_none())
    );
}

#[test]
fn bitmap_transforms_use_the_current_bounds_and_survive_box_copying() {
    let e = run(
        r#"
\size{\XeTeXpicfile s.png }
\size{\XeTeXpicfile "two words.jpg" width 50pt xscaled 2000}
\size{\XeTeXpicfile s.png xscaled 2000 yscaled 500}
\size{\XeTeXpicfile s.png rotated 30.25}
\size{\XeTeXpicfile s.png rotated 30 height 60pt scaled 500}
\size{\XeTeXpicfile s.png width 50pt rotated 90}
\size{\XeTeXpicfile s.png rotated 90 width 50pt}
\size{\XeTeXpicfile s.png rotated 45 rotated -45}
\setbox0=\vbox{\XeTeXpicfile s.png rotated 30}
\W{\number\wd0,\number\ht0,\number\dp0}
\shipout\hbox{\copy0\box0}
\end"#,
        true,
    );
    check(
        &e,
        &[
            "2631271,1315635,0",
            "3276800,1638400,0",
            "5262541,657818,0",
            "2935768,2462058,0",
            "4703463,3932160,0",
            "1638400,3276800,0",
            "3276800,6553600,0",
            "3946906,3946906,0",
            "2936565,2455009,0",
        ],
    );
    assert_eq!(
        special_count(
            &e,
            "pdf:image matrix 0.86603 0.5 -0.49998 0.86603 9.96265 0.0 page 0 (./s.png)"
        ),
        2
    );
    assert_eq!(
        special_count(
            &e,
            "pdf:image matrix 1.24533 0.0 0.0 1.24533 0.0 0.0 page 0 (./two words.jpg)"
        ),
        1
    );
}

#[test]
fn missing_and_wrong_formats_consume_the_options_and_leave_no_node() {
    let e = run(
        r"
\setbox0=\hbox{\XeTeXpicfile box.pdf width 25pt \XeTeXpdffile s.png page 2 trim \XeTeXpicfile missing.png rotated 90}
\W{\number\wd0,\number\ht0,\number\dp0}
\end",
        true,
    );
    let log = String::from_utf8_lossy(&e.log_file);
    assert_eq!(e.history, 2, "{log}");
    assert_eq!(
        log.matches("Unable to load picture or PDF file").count(),
        3,
        "{log}"
    );
    assert_eq!(e.outputs["answers.txt"].as_ref(), b"0,0,0\n");
}

#[test]
fn bare_horizontal_pictures_repeat_movements_relative_to_the_saved_position() {
    use tex_engine::pdf::page::PageOp;

    let e = run(
        r"
\shipout\hbox{\XeTeXpicfile s.png \XeTeXpicfile s.png \XeTeXpicfile s.png }
\end",
        false,
    );
    check(&e, &[]);
    let positions: Vec<_> = e
        .pdf
        .pages
        .get(0)
        .unwrap()
        .ops
        .iter()
        .filter_map(|op| {
            if let &PageOp::Object { h, v, origin, .. } = op {
                assert!(origin > 0);
                Some((h, v))
            } else {
                None
            }
        })
        .collect();
    let (x, y) = positions[0];
    assert_eq!(
        positions,
        [
            (x, y),
            (x + 2631271, y + 1315635),
            (x + 3 * 2631271, y + 2 * 1315635)
        ]
    );
}

#[test]
fn direct_pdf_and_preview_share_the_special_picture_pipeline() {
    let mut e = run(
        r"
\shipout\vbox{\hbox{\XeTeXpicfile s.png rotated 30}
\XeTeXpdffile box.pdf page 2 width 30pt
\XeTeXpdffile box.pdf page 1 trim }
\end",
        false,
    );
    check(&e, &[]);
    let preview = e.single_page_files(&[0], "picture.pdf");
    assert_eq!(preview.len(), 1);
    for bytes in [e.outputs["picture.pdf"].as_ref(), preview[0].as_ref()] {
        let pdf = lopdf::Document::load_mem(bytes).unwrap();
        let data = pdf.get_page_content(pdf.get_pages()[&1]);
        assert_eq!(String::from_utf8_lossy(&data).matches(" Do").count(), 3);
        for (kind, count) in [("Image", 1), ("Form", 2)] {
            let found = pdf
                .objects
                .values()
                .filter(|object| {
                    object
                        .as_stream()
                        .ok()
                        .and_then(|stream| stream.dict.get(b"Subtype").ok())
                        .and_then(|s| s.as_name().ok())
                        == Some(kind.as_bytes())
                })
                .count();
            assert_eq!(found, count, "{kind}");
        }
    }
}
