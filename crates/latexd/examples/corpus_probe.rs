//! Compiles one project once with a selected driver and prints a JSON summary.
//! Usage: corpus_probe <project-root> <toplevel> <build-root> <internal|external>
use camino::Utf8PathBuf;
use latexd::compiler::{CompileRequest, CompilerDriver};
use tex_world::ProjectManifest;

#[tokio::main]
async fn main() {
    let args = std::env::args().collect::<Vec<_>>();
    let root = Utf8PathBuf::from(&args[1]);
    let toplevel = Utf8PathBuf::from(&args[2]);
    let build_root = Utf8PathBuf::from(&args[3]);
    let bin = (args[4] == "internal").then(|| "internal".to_string());
    let manifest = ProjectManifest::discover(&root).expect("manifest");
    let start = std::time::Instant::now();
    let result = CompilerDriver::new(bin, Vec::new())
        .with_preview_artifacts()
        .compile(CompileRequest {
            root,
            manifest,
            toplevel,
            rev: 1,
            build_root,
            changed_files: Vec::new(),
        })
        .await;
    let seconds = start.elapsed().as_secs_f64();
    match result {
        Ok(outcome) => println!(
            "{}",
            serde_json::json!({"ok": true, "seconds": seconds, "pages": outcome.renderer_page_metadata.len(), "pdf": outcome.pdf_path, "diagnostics": outcome.diagnostics.len()})
        ),
        Err(failure) => println!(
            "{}",
            serde_json::json!({"ok": false, "seconds": seconds, "message": failure.message, "diagnostics": failure.diagnostics.iter().take(3).map(|d| d.message.clone()).collect::<Vec<_>>()})
        ),
    }
}
