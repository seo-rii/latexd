//! Runs Knuth's TRIP test and compares every line with his reference output.
//!
//! The reference files (CTAN: systems/knuth/dist/tex) are not part of this
//! repository. Without `TEX_ENGINE_TRIP_DIR` the test reports that it was skipped.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tex_engine::{Config, Engine, FileKind, Host, HostFile};

struct DirHost(PathBuf);

impl Host for DirHost {
    fn read(&mut self, name: &str, _kind: FileKind) -> Option<HostFile> {
        let data = std::fs::read(self.0.join(name)).ok()?;
        Some(HostFile {
            path: Arc::from(name),
            data: Arc::from(data),
        })
    }
}

fn trip_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("TEX_ENGINE_TRIP_DIR")?);
    dir.join("trip.tex").is_file().then_some(dir)
}

fn config(ini: bool) -> Config {
    Config {
        ini,
        extended: false,
        error_line: 64,
        half_error_line: 32,
        max_print_line: 72,
        dvi_buf_size: 800,
        // Keep the mode that the program or the format chooses.
        interaction: -1,
        eight_bit: false,
        epoch_seconds: 0,
        ..Config::default()
    }
}

/// Lines that tripman.tex allows to differ: banner, memory and string usage.
fn may_differ(line: &str) -> bool {
    line.starts_with("This is TeX, Version")
        || line.starts_with("** &trip")
        || line.starts_with("**&trip")
        || line.starts_with("Memory usage before:")
        || line.contains(" strings of total length ")
        || line.contains(" memory locations dumped; ")
        || line.ends_with(" multiletter control sequences")
        || line.contains(" multiletter control sequences out of ")
        || line.contains(" strings out of ")
        || line.contains(" string characters out of ")
        || line.contains(" words of memory out of ")
        || line.contains(" words of font info for ")
        || line.contains(" hyphenation exceptions out of ")
        || line.contains(" stack positions out of ")
        || line.starts_with("Hyphenation trie of length ")
}

/// Glue ratios are real numbers, and tripman.tex allows other rounding.
fn same_line(got: &str, want: &str) -> bool {
    let split = |line: &str| {
        let (before, after) = line.split_once("glue set ")?;
        let end = after
            .find(|c: char| !"-<>.".contains(c) && !c.is_ascii_digit())
            .unwrap_or(after.len());
        let ratio: f64 = after[..end]
            .trim_matches(['-', '<', '>', ' '])
            .parse()
            .ok()?;
        Some((before.to_owned(), ratio, after[end..].to_owned()))
    };
    match (split(got), split(want)) {
        _ if got == want => true,
        (Some(got), Some(want)) => {
            got.0 == want.0 && got.2 == want.2 && (got.1 - want.1).abs() <= 1e-6 * want.1.max(1.0)
        }
        _ => may_differ(got) && may_differ(want),
    }
}

fn differences(kind: &str, got: &[u8], want: &[u8]) -> Vec<String> {
    let text = |bytes: &[u8]| -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for line in String::from_utf8_lossy(bytes).lines() {
            // A long statistics line can fill the width; TeX then starts a new line.
            let after_statistics = lines.last().is_some_and(|last| may_differ(last));
            if !(line.is_empty() && after_statistics) {
                lines.push(line.trim_end().to_owned());
            }
        }
        lines
    };
    let (got, want) = (text(got), text(want));
    let mut out = Vec::new();
    for index in 0..got.len().max(want.len()) {
        match (got.get(index), want.get(index)) {
            (Some(g), Some(w)) if same_line(g, w) => {}
            (g, w) => out.push(format!("{kind}:{}\n  want {w:?}\n  got  {g:?}", index + 1)),
        }
    }
    out
}

fn reference(dir: &Path, name: &str) -> Vec<u8> {
    std::fs::read(dir.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
}

#[test]
fn trip_test_matches_the_reference_output() {
    let Some(dir) = trip_dir() else {
        eprintln!("skipped: TEX_ENGINE_TRIP_DIR does not point to the TRIP test files");
        return;
    };
    let save = std::env::var_os("TEX_ENGINE_TRIP_OUT").map(PathBuf::from);
    let keep = |name: &str, data: &[u8]| {
        if let Some(out) = &save {
            std::fs::create_dir_all(out).unwrap();
            std::fs::write(out.join(name), data).unwrap();
        }
    };

    // Step 1: the format file.
    let mut ini = Engine::initex(config(true), Some(Box::new(DirHost(dir.clone()))));
    ini.term_in.push_back(b"\\input trip".to_vec());
    ini.run("");
    keep("tripin.log", &ini.log_file);
    keep("tripin.fot", &ini.term_out);
    let format = ini
        .outputs
        .get("trip.fmt")
        .expect("the first run writes trip.fmt")
        .clone();

    // Step 2: the test itself, started with the format.
    let host = DirHost(dir.clone());
    let mut trip = Engine::from_format(config(false), Some(Box::new(host)), &format).unwrap();
    trip.run(" &trip  trip ");
    keep("trip.log", &trip.log_file);
    keep("trip.fot", &trip.term_out);
    keep("trip.dvi", &trip.ship.dvi);
    for (name, data) in &trip.outputs {
        keep(name, data);
    }

    let mut wrong = differences("tripin.log", &ini.log_file, &reference(&dir, "tripin.log"));
    wrong.extend(differences(
        "trip.log",
        &trip.log_file,
        &reference(&dir, "trip.log"),
    ));
    let dvi = reference(&dir, "trip.dvi");
    // Two of the glue settings of the reference were rounded in single precision.
    let changed = trip
        .ship
        .dvi
        .iter()
        .zip(&dvi)
        .filter(|(a, b)| a != b)
        .count();
    if trip.ship.dvi.len() != dvi.len() || changed > 2 {
        wrong.push(format!(
            "trip.dvi: {} bytes instead of {}, {changed} of them wrong",
            trip.ship.dvi.len(),
            dvi.len()
        ));
    }
    if let Some(tripos) = trip.outputs.get("tripos.tex") {
        wrong.extend(differences(
            "tripos.tex",
            tripos,
            &reference(&dir, "tripos.tex"),
        ));
    } else {
        wrong.push("tripos.tex was not written".into());
    }
    let shown = wrong
        .iter()
        .take(20)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    assert!(wrong.is_empty(), "{} differences\n{shown}", wrong.len());
}
