//! Broken files must end with messages: no panic, and no work beyond the limits.
//!
//! The files of `tests/cases` get random changes. The same seed makes the same files.
//! `TEX_BIBTEX_FUZZ=SEED,COUNT` runs other ones, and names those that fail.

use std::path::Path;
use std::sync::Arc;

use tex_bibtex::{FileKind, Limits, Options, need, run};

const LIMITS: Limits = Limits {
    steps: 200_000,
    memory: 4 << 20,
    output: 1 << 20,
};

const PIECES: &[&[u8]] = &[
    b"{",
    b"}",
    b"{\\",
    b"{\\'e}",
    b"\"",
    b"#",
    b"#-2147483648 ",
    b"#2147483647 ",
    b"'",
    b"%",
    b",",
    b"=",
    b"\\",
    b"@",
    b"\n",
    b"\r\n",
    b"\n\n",
    b" ",
    b"\0",
    b"\x7f",
    b"\xff",
    b" and ",
    b"~",
    b"-",
    b":",
    b" call.type$ ",
    b" while$ ",
    b" if$ ",
    b" duplicate$ * ",
    b" #1 \"{ff{}}{vv~}{ll~~}{jj}\" format.name$ ",
    b" \"t\" change.case$ ",
    b" substring$ ",
    b" text.prefix$ ",
    b" int.to.chr$ ",
    b" :=",
    b" stack$ ",
    b" READ ",
    b" ENTRY ",
    b" ITERATE ",
    b"\\citation{*}\n",
    b"crossref = {one}, ",
];

/// The generator xorshift64.
struct Random(u64);

impl Random {
    fn new(seed: u64) -> Self {
        let mut random = Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        random.below(1);
        random
    }

    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % end.max(1)
    }
}

fn change(data: &mut Vec<u8>, other: &[u8], random: &mut Random) {
    let at = random.below(data.len() + 1);
    let end = data.len().min(at + random.below(40));
    match random.below(6) {
        0 => {
            data.drain(at..end);
        }
        1 => data.truncate(at),
        2 => {
            let piece = data[at..end].to_vec();
            let to = random.below(data.len() + 1);
            data.splice(to..to, piece);
        }
        3 => {
            let from = random.below(other.len());
            let end = other.len().min(from + random.below(200));
            data.splice(at..at, other[from..end].iter().copied());
        }
        _ => {
            let piece = PIECES[random.below(PIECES.len())];
            data.splice(at..at, piece.iter().copied());
        }
    }
}

fn load_cases() -> Vec<[Vec<u8>; 3]> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases");
    let load = |name: &str| std::fs::read(folder.join(name)).expect(name);
    [
        ("functions", "functions"),
        ("labels", "labels"),
        ("texts", "texts"),
        ("mistakes", "labels"),
        ("unfinished", "broken"),
        ("labels", "broken"),
        ("functions", "broken"),
    ]
    .iter()
    .map(|(style, database)| {
        let aux = format!(
            "\\citation{{one,Ant,ant}}\n\\citation{{*}}\n\\citation{{first,in1}}\n\
             \\bibstyle{{s}}\n\\bibdata{{d}}\n{}",
            if style == database {
                ""
            } else {
                "\\@input{x.aux}\n"
            }
        );
        [
            aux.into_bytes(),
            load(&format!("{style}.bst")),
            load(&format!("{database}.bib")),
        ]
    })
    .collect()
}

fn run_changed(seed: u64, cases: &[[Vec<u8>; 3]]) {
    let mut random = Random::new(seed);
    let mut files = cases[random.below(cases.len())].clone();
    for _ in 0..1 + random.below(8) {
        let other = &cases[random.below(cases.len())][random.below(3)];
        change(&mut files[random.below(3)], other, &mut random);
    }
    let files = files.map(|data| Arc::<[u8]>::from(data));
    let mut read = |_: &str, kind| {
        let index = match kind {
            FileKind::Aux => 0,
            FileKind::Bst => 1,
            FileKind::Bib => 2,
        };
        Some(files[index].clone())
    };
    let options = Options {
        limits: LIMITS,
        ..Options::default()
    };
    let output = run("job.aux", &options, &mut read);
    assert!(output.bbl.len() + output.blg.len() < 4 * LIMITS.output);
    need("job.aux", None, &mut read);
}

#[test]
fn changed_files() {
    let cases = load_cases();
    let wanted = std::env::var("TEX_BIBTEX_FUZZ").unwrap_or_default();
    let (seed, count) = wanted.split_once(',').unwrap_or(("0", "3000"));
    let seed: u64 = seed.parse().expect("a seed");
    let count: u64 = count.parse().expect("a count");
    for seed in seed..seed + count {
        let result = std::panic::catch_unwind(|| run_changed(seed, &cases));
        assert!(result.is_ok(), "seed {seed}");
    }
}
