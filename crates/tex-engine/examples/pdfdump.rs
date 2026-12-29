//! Compares PDF files by what they contain.
//!
//!     pdfdump FILE.pdf            describes the file
//!     pdfdump WANT.pdf GOT.pdf    shows the lines that differ
//!
//! `scripts/compare_tex_engine.py` uses it.

#[path = "../tests/pdf_dump/mod.rs"]
mod pdf_dump;

use pdf_dump::{describe, same_line};

fn main() {
    let files: Vec<Vec<String>> = std::env::args()
        .skip(1)
        .map(|path| describe(&std::fs::read(&path).unwrap_or_default()))
        .collect();
    match &files[..] {
        [file] => file.iter().for_each(|line| println!("{line}")),
        [want, got] => {
            for index in 0..want.len().max(got.len()) {
                let lines = [want.get(index), got.get(index)];
                if let [Some(one), Some(two)] = lines
                    && same_line(one, two)
                {
                    continue;
                }
                for (mark, line) in ['-', '+'].into_iter().zip(lines) {
                    if let Some(line) = line {
                        println!("{mark}{line}");
                    }
                }
            }
        }
        _ => {
            eprintln!("usage: pdfdump FILE.pdf [GOT.pdf]");
            std::process::exit(2);
        }
    }
}
