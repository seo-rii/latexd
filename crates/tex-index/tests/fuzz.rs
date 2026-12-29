//! Broken files must end with messages: no panic, and no output beyond the limit.
//!
//! The files of `tests/cases` get random changes. The same seed makes the same files.
//! `TEX_INDEX_FUZZ=SEED,COUNT` runs other ones.

use std::path::Path;

use tex_index::{Command, File, FileKind, Files, Limits, run};

const LIMITS: Limits = Limits { output: 1 << 20 };

const PIECES: &[&[u8]] = &[
    b"{",
    b"}",
    b"}{",
    b"\"",
    b"@",
    b"!",
    b"|",
    b"|(",
    b"|)",
    b"\\",
    b"-",
    b" ",
    b"\t",
    b"\n",
    b"\r\n",
    b"\0",
    b"\x7f",
    b"\xff",
    b"%",
    b"'",
    b"i",
    b"C",
    b"4294967295",
    b"99999999999999999999",
    b"\\indexentry{",
    b"\nline_max ",
    b"\nindent_length ",
    b"\npage_compositor \"\"\n",
    b"\npage_precedence \"\"\n",
    b"\nsuffix_2p \"\"\n",
];

/// The generator SplitMix64.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((value ^ (value >> 31)) % end.max(1) as u64) as usize
    }

    fn change(&mut self, data: &mut Vec<u8>) {
        for _ in 0..1 + self.below(6) {
            let start = self.below(data.len() + 1);
            let end = (start + self.below(20)).min(data.len());
            match self.below(4) {
                0 => drop(data.drain(start..end)),
                1 => {
                    let copy = data[start..end].to_vec();
                    let place = self.below(data.len() + 1);
                    data.splice(place..place, copy);
                }
                _ => {
                    let piece = PIECES[self.below(PIECES.len())];
                    data.splice(start..start, piece.iter().copied());
                }
            }
        }
    }
}

#[test]
fn random_changes() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases");
    let (seed, count) = std::env::var("TEX_INDEX_FUZZ")
        .ok()
        .and_then(|text| {
            let (seed, count) = text.split_once(',')?;
            Some((seed.parse().ok()?, count.parse().ok()?))
        })
        .unwrap_or((0, 400));
    let cases = [
        ("order", "order.ist", ""),
        ("letters", "style.ist", "-l -c"),
        ("german", "german.ist", "-g"),
        ("ranges", "style.ist", "-p any"),
        ("explicit", "errors.ist", "-r"),
        ("style", "style.ist", "-L"),
        ("errors", "errors.ist", "-c"),
    ];
    for seed in seed..seed + count {
        let mut random = Random(seed);
        let (name, style, options) = cases[random.below(cases.len())];
        let mut command = Command::parse(options.split_whitespace()).unwrap();
        command.options.style = (random.below(3) > 0).then(|| style.to_owned());
        let files = Files {
            inputs: vec![format!("{name}.idx")],
            output: "a.ind".to_owned(),
            transcript: "a.ilg".to_owned(),
        };
        let output = run(&files, &command.options, LIMITS, &mut |name, kind| {
            let mut data = match kind {
                FileKind::Log => b"[1] [2".to_vec(),
                _ => std::fs::read(folder.join(name)).unwrap_or_default(),
            };
            random.change(&mut data);
            Some(File {
                path: name.to_owned(),
                data: data.into(),
            })
        });
        assert!(output.ind.len() <= LIMITS.output, "seed {seed}");
        assert!(output.ilg.len() <= LIMITS.output + 1000, "seed {seed}");
    }
}
