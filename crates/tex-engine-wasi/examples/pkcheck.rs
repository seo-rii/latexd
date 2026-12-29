//! Compare the browser's GF fallback with a reference PK, using the same
//! bitmap decoder the PDF backend uses. Prints the number of matched glyphs.

use std::fs;
use std::path::Path;

use tex_engine::{FileKind, Host, HostFile, pdf::bitmap};
use tex_engine_wasi::{Outside, files::ProjectHost};

struct NoFiles;

impl Outside for NoFiles {
    fn tex_file(&mut self, _: &str, _: FileKind) -> Option<HostFile> {
        None
    }
}

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let (Some(input), Some(reference), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: pkcheck NAME.DPIgf REFERENCE.pk".to_owned());
    };
    let name = Path::new(&input)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("expected a GF file name")?;
    let base = name.strip_suffix("gf").ok_or("expected a GF file")?;
    let mut host = ProjectHost {
        project: Default::default(),
        outside: Box::new(NoFiles),
        after_page: Default::default(),
        epoch_seconds: 0,
        known: Default::default(),
    };
    host.project
        .set(name, fs::read(&input).map_err(|err| err.to_string())?)?;
    let generated = host
        .read(&format!("{base}pk"), FileKind::Bitmap)
        .ok_or("no generated PK")?;
    let got = bitmap::parse(&generated.data).ok_or("invalid generated PK")?;
    let data = fs::read(reference).map_err(|err| err.to_string())?;
    let expected = bitmap::parse(&data).ok_or("invalid reference PK")?;
    if expected.is_empty() || got.len() != expected.len() {
        return Err(format!(
            "{} glyphs in reference, {} generated",
            expected.len(),
            got.len()
        ));
    }
    for (code, glyph) in &expected {
        if got.get(code) != Some(glyph) {
            return Err(format!(
                "glyph {code} is missing or differs in size, offset or pixels"
            ));
        }
    }
    println!("{}", expected.len());
    Ok(())
}
