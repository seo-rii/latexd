mod included_pdf;

use std::{collections::BTreeMap, fs, path::Path};

use serde::{Deserialize, Serialize};
use tex_render_model::{BrowserBuildMetadata, BrowserPagesArtifact, RenderEventStream};
use tex_tokens::ControlSequenceInterner;

const WORKSPACE: &str = "/workspace";

#[derive(Debug, Deserialize)]
struct CompileRequest {
    #[serde(default)]
    revision: u64,
    entry: String,
    files: Vec<String>,
    #[serde(default)]
    pdf_pages: BTreeMap<String, Vec<included_pdf::PdfPage>>,
}

#[derive(Debug, Serialize)]
struct CompileResponse {
    schema_version: u32,
    success: bool,
    event_count: usize,
    page_count: usize,
    extracted_text: String,
    diagnostics: Vec<String>,
    error: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    included_pdfs: Vec<String>,
}

fn main() {
    let response = compile().unwrap_or_else(|error| CompileResponse {
        schema_version: 1,
        success: false,
        event_count: 0,
        page_count: 0,
        extracted_text: String::new(),
        diagnostics: Vec::new(),
        error: Some(error),
        included_pdfs: Vec::new(),
    });
    let bytes = serde_json::to_vec(&response).expect("compile response should serialize");
    fs::write(Path::new(WORKSPACE).join("output.json"), bytes)
        .expect("WASI memfs should accept output.json");
}

fn explicit_error_message(diagnostics: &[tex_vm::VmDiagnostic]) -> Option<String> {
    diagnostics
        .iter()
        .find(|diagnostic| matches!(&diagnostic.kind, tex_vm::VmDiagnosticKind::ExplicitError))
        .map(|diagnostic| format!("{:?}: {}", diagnostic.kind, diagnostic.detail))
}

// Match the directory editor's decodeBrowserSource. A single bibliography can
// contain both UTF-8 and older Western text, so only recover malformed bytes.
fn decode_source(path: &str, bytes: Vec<u8>, diagnostics: &mut Vec<String>) -> String {
    let mut source = match String::from_utf8(bytes) {
        Ok(source) => source,
        Err(error) => {
            let mut source = String::with_capacity(error.as_bytes().len());
            let mut recovered = 0;
            for chunk in error.as_bytes().utf8_chunks() {
                source.push_str(chunk.valid());
                recovered += chunk.invalid().len();
                source.extend(chunk.invalid().iter().copied().map(windows_1252));
            }
            diagnostics.push(format!(
                "{path}: interpreted {recovered} invalid UTF-8 byte(s) as Windows-1252"
            ));
            source
        }
    };
    if source.starts_with('\u{feff}') {
        source.remove(0);
    }
    source
}

fn windows_1252(byte: u8) -> char {
    // Only this range differs from Latin-1 in the browser's Windows-1252 decoder.
    const C1: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9f => C1[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

fn compile() -> Result<CompileResponse, String> {
    let request: CompileRequest = serde_json::from_slice(
        &fs::read(Path::new(WORKSPACE).join("request.json")).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    let entry = normalize_path(&request.entry)?;
    let mut sources = BTreeMap::new();
    let mut diagnostics = Vec::new();
    for file in request.files {
        let path = normalize_path(&file)?;
        if !is_tex_source(&path) {
            continue;
        }
        let bytes = fs::read(Path::new(WORKSPACE).join(&path))
            .map_err(|error| format!("failed to read {path}: {error}"))?;
        let source = decode_source(&path, bytes, &mut diagnostics);
        sources.insert(path, source);
    }
    let source = sources
        .get(&entry)
        .ok_or_else(|| format!("entry source `{entry}` is missing"))?;

    let mut interner = ControlSequenceInterner::new();
    let mut vm = tex_vm::Vm::new(&mut interner);
    vm.set_file_root(WORKSPACE);
    vm.set_entry_source_path(entry.clone());
    for (path, mounted_source) in &sources {
        if path != &entry {
            vm.mount_file(path, mounted_source);
        }
    }
    vm.enable_render_event_capture();
    vm.enable_structured_table_events();
    let outcome = vm.run_plain(source);
    let explicit_error = explicit_error_message(&outcome.diagnostics);
    diagnostics.extend(
        outcome
            .diagnostics
            .iter()
            .map(|diagnostic| format!("{:?}: {}", diagnostic.kind, diagnostic.detail)),
    );
    if let Some(error) = explicit_error {
        return Ok(CompileResponse {
            schema_version: 1,
            success: false,
            event_count: 0,
            page_count: 0,
            extracted_text: String::new(),
            diagnostics,
            error: Some(error),
            included_pdfs: Vec::new(),
        });
    }
    let mut stream = RenderEventStream::new(Some(entry), outcome.render_events);
    let included_pdfs = included_pdf::prepare(&mut stream, &request.pdf_pages, |asset_ref| {
        fs::read(Path::new(WORKSPACE).join(asset_ref))
            .map_err(|error| format!("failed to read {asset_ref}: {error}"))
    })?;
    let event_count = stream.events.len();
    let document = tex_layout::build_document_ir(&stream, &());
    let extracted_text = document.extracted_text();
    let pages = tex_layout::build_page_display_lists(
        &document,
        tex_layout::PageDisplayListOptions::for_document_ir(&document),
    );
    let fonts = tex_fonts::browser_font_assets_for_pages(&pages);
    let pages_artifact = BrowserPagesArtifact::one_shot(request.revision, pages, fonts);
    let build_metadata = BrowserBuildMetadata::one_shot(
        request.revision,
        event_count as u64,
        diagnostics.len() as u64,
        &pages_artifact,
    );
    let pdf = tex_pdf::render_display_list_pdf_with_assets_and_tex_fonts(
        &pages_artifact.pages,
        |asset_ref| {
            let path = normalize_path(asset_ref).ok()?;
            fs::read(Path::new(WORKSPACE).join(path)).ok()
        },
    );
    let pages_json = serde_json::to_vec(&pages_artifact)
        .map_err(|error| format!("failed to serialize pages.json: {error}"))?;
    let build_meta_json = serde_json::to_vec(&build_metadata)
        .map_err(|error| format!("failed to serialize build-meta.json: {error}"))?;
    fs::write(Path::new(WORKSPACE).join("output.pdf"), pdf).map_err(|error| error.to_string())?;
    fs::write(Path::new(WORKSPACE).join("pages.json"), pages_json)
        .map_err(|error| error.to_string())?;
    fs::write(
        Path::new(WORKSPACE).join("build-meta.json"),
        build_meta_json,
    )
    .map_err(|error| error.to_string())?;
    Ok(CompileResponse {
        schema_version: 1,
        success: true,
        event_count,
        page_count: pages_artifact.pages.len(),
        extracted_text,
        diagnostics,
        error: None,
        included_pdfs,
    })
}

fn normalize_path(path: &str) -> Result<String, String> {
    // The browser sends virtual paths. Keep the same rules on Windows
    // (where a root without a drive is not absolute) and WASI.
    let path = path.replace('\\', "/");
    let invalid = || format!("unsafe project path `{path}`");
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "." => continue,
            "" | ".." => return Err(invalid()),
            _ if part.as_bytes().get(1) == Some(&b':')
                && part.as_bytes()[0].is_ascii_alphabetic() =>
            {
                return Err(invalid());
            }
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        return Err(invalid());
    }
    Ok(parts.join("/"))
}

fn is_tex_source(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| {
            ["tex", "sty", "cls", "cfg", "def", "bbl"]
                .iter()
                .any(|suffix| extension.eq_ignore_ascii_case(suffix))
        })
}

#[cfg(test)]
mod tests {
    use tex_tokens::ControlSequenceInterner;
    use tex_vm::Vm;

    use super::{decode_source, explicit_error_message, is_tex_source, normalize_path};

    #[test]
    fn source_extensions_match_the_editor_without_decoding_assets() {
        for suffix in ["TEX", "Sty", "CLS", "cfg", "Def", "BBL"] {
            assert!(is_tex_source(&format!("nested/Source.{suffix}")));
        }
        assert!(!is_tex_source("nested/Source.tex.png"));
        assert!(!is_tex_source("figure.pdf"));
    }

    #[test]
    fn mixed_legacy_bytes_keep_valid_utf8_in_mounted_sources() {
        let mut diagnostics = Vec::new();
        let entry = decode_source(
            "Main.TEX",
            "\u{feff}\\input{chapter}".as_bytes().to_vec(),
            &mut diagnostics,
        );
        assert_eq!(entry, r"\input{chapter}");
        assert!(diagnostics.is_empty());
        let chapter = decode_source(
            "chapter.tex",
            b"\xef\xbb\xbfCaf\xe9 \xcf\x80 \x92 fin".to_vec(),
            &mut diagnostics,
        );
        assert_eq!(chapter, "Café π ’ fin");
        assert_eq!(
            diagnostics,
            ["chapter.tex: interpreted 2 invalid UTF-8 byte(s) as Windows-1252"]
        );

        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.mount_file("chapter.tex", &chapter);
        assert_eq!(vm.run_plain(&entry).output.trim(), chapter);
    }

    #[test]
    fn project_paths_are_relative_and_sandboxed() {
        assert_eq!(
            normalize_path("./sections/intro.tex").unwrap(),
            "sections/intro.tex"
        );
        assert!(normalize_path("../secret.tex").is_err());
        assert!(normalize_path("/etc/passwd").is_err());
        for path in [
            "",
            ".",
            r"\rooted",
            ".//rooted",
            r"C:\rooted",
            "C:relative",
            "./D:/a",
            r"dir\..\a",
        ] {
            assert!(normalize_path(path).is_err(), "{path}");
        }
        assert_eq!(
            normalize_path("./dir/./paper.tex").unwrap(),
            "dir/paper.tex"
        );
    }

    #[test]
    fn explicit_tex_errors_fail_the_browser_build() {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        let outcome = vm.run_plain(r"\errmessage{browser failure}");

        assert_eq!(
            explicit_error_message(&outcome.diagnostics).as_deref(),
            Some("ExplicitError: errmessage: browser failure")
        );
    }

    #[test]
    fn article_supports_renewing_equation_numbers_but_rejects_unknown_commands() {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        vm.enable_render_event_capture();
        vm.enable_structured_table_events();
        let outcome = vm.run_plain(
            r"\documentclass{article}\usepackage{amsmath}\numberwithin{equation}{section}\renewcommand{\theequation}{\thesection.\arabic{equation}}\begin{document}\stepcounter{section}\stepcounter{equation}[\theequation]\end{document}",
        );
        assert_eq!(explicit_error_message(&outcome.diagnostics), None);
        assert_eq!(outcome.output.trim(), "[1.1]");
        let invalid = vm.run_plain(r"\renewcommand{\missingcounterformat}{x}");
        assert!(explicit_error_message(&invalid.diagnostics).is_some());
    }

    #[test]
    fn recoverable_vm_diagnostics_keep_the_browser_build_available() {
        let mut interner = ControlSequenceInterner::new();
        let mut vm = Vm::new(&mut interner);
        let outcome = vm.run_plain(r"\undefinedcommand");

        assert!(explicit_error_message(&outcome.diagnostics).is_none());
    }
}
