//! Lists the fonts of this system by their names, as `web/tex/fonts.c` reads them for XeTeX.

use std::{
    collections::{BTreeSet, HashMap},
    env,
    fs::{self, File},
    io::{self, Read as _, Seek as _, SeekFrom},
};

use anyhow::Result;
use camino::{Utf8Path, Utf8PathBuf};

use super::{
    files::stamp,
    prepare::{Inputs, replace},
};
use crate::platform::to_guest;

/// Tables with names are small. This is far more than any font has.
const NAMES_BYTES: usize = 4 << 20;
/// Folders in folders, in case that links make a circle.
const MAX_DEPTH: usize = 8;

/// Where the installed XeTeX finds fonts by name, apart from TeX Live itself.
fn system_directories() -> Vec<Utf8PathBuf> {
    let home = |rest: &str| Some(Utf8PathBuf::from(env::var("HOME").ok()?).join(rest));
    let within = |name: &str, rest: &str| Some(Utf8PathBuf::from(env::var(name).ok()?).join(rest));
    let directories = if cfg!(windows) {
        vec![
            within("WINDIR", "Fonts"),
            within("LOCALAPPDATA", "Microsoft/Windows/Fonts"),
        ]
    } else if cfg!(target_os = "macos") {
        vec![
            Some("/System/Library/Fonts".into()),
            Some("/Library/Fonts".into()),
            Some("/Network/Library/Fonts".into()),
            home("Library/Fonts"),
        ]
    } else {
        vec![
            Some("/usr/share/fonts".into()),
            Some("/usr/local/share/fonts".into()),
            home(".local/share/fonts"),
            home(".fonts"),
        ]
    };
    directories.into_iter().flatten().collect()
}

/// Writes the list to `target` and returns what it depends on. `trees` are those of TeX Live, whose
/// fonts XeTeX knows by name on Windows.
pub fn list(target: &Utf8Path, trees: &[Utf8PathBuf]) -> Result<Inputs> {
    let mut inputs = Inputs::new();
    let mut note = |path: &Utf8Path| {
        if let Some(stamp) = fs::metadata(path).ok().as_ref().and_then(stamp) {
            inputs.push((path.to_owned(), stamp));
        }
    };
    let mut files = Vec::new();
    for directory in system_directories() {
        collect(&directory, 0, &mut files, &mut note);
    }
    if cfg!(windows) {
        for tree in trees {
            // This changes with the packages. To look at all folders each time takes too long.
            note(&tree.join("ls-R"));
            for kind in ["opentype", "truetype"] {
                collect(&tree.join("fonts").join(kind), 0, &mut files, &mut |_| {});
            }
        }
    }
    files.sort();
    files.dedup();

    // Fonts that were there the last time are not opened again.
    let record = target.with_extension("known");
    let known = fs::read_to_string(&record).unwrap_or_default();
    let known = known
        .split('\0')
        .filter_map(|entry| entry.split_once('\n'))
        .collect::<HashMap<_, _>>();
    let (mut list, mut entries) = (String::new(), String::new());
    for path in files {
        let Some((size, modified)) = fs::metadata(&path).ok().as_ref().and_then(stamp) else {
            continue;
        };
        let key = format!("{size}:{modified}:{path}");
        let lines = match known.get(key.as_str()) {
            Some(lines) => (*lines).to_owned(),
            None => describe(&path).unwrap_or_default(),
        };
        list.push_str(&lines);
        entries.push_str(&format!("{key}\n{lines}\0"));
    }
    replace(target, list.as_bytes())?;
    replace(&record, entries.as_bytes())?;
    note(target);
    inputs.sort();
    Ok(inputs)
}

fn collect(
    directory: &Utf8Path,
    depth: usize,
    files: &mut Vec<Utf8PathBuf>,
    note: &mut dyn FnMut(&Utf8Path),
) {
    let Ok(entries) = directory.read_dir_utf8() else {
        return;
    };
    note(directory);
    for entry in entries.flatten() {
        let path = entry.path();
        let is_font = path.extension().is_some_and(|extension| {
            ["otf", "ttf", "ttc", "otc"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        });
        if is_font {
            files.push(path.to_owned());
        } else if depth < MAX_DEPTH && path.is_dir() {
            collect(path, depth + 1, files, note);
        }
    }
}

/// A line for each font in a file.
fn describe(path: &Utf8Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut head = [0; 12];
    file.read_exact(&mut head)?;
    let faces = if &head[..4] == b"ttcf" {
        let count = u32_at(&head, 8).unwrap_or(0).min(256) as usize;
        let mut offsets = vec![0; 4 * count];
        file.read_exact(&mut offsets)?;
        (0..count)
            .filter_map(|index| u32_at(&offsets, 4 * index))
            .collect()
    } else {
        vec![0]
    };
    let mut lines = String::new();
    for (index, offset) in faces.into_iter().enumerate() {
        let Ok(Some(names)) = names(&mut file, offset) else {
            continue;
        };
        let values = |kinds: &[u16]| {
            let mut seen = BTreeSet::new();
            let mut text = String::new();
            for kind in kinds {
                for (_, name) in names.iter().filter(|(known, _)| known == kind) {
                    if seen.insert(name) {
                        text.push_str(name);
                        text.push('\x1f');
                    }
                }
            }
            text
        };
        // Those of its preferred, its plain and its other family.
        let (families, styles) = (values(&[21, 16, 1]), values(&[22, 17, 2]));
        if families.is_empty() {
            continue;
        }
        // XeTeX reads weight, width and slant of such fonts itself.
        lines.push_str(&format!(
            "{}\t{index}\t80\t100\t0\t{families}\t{styles}\t{}\n",
            to_guest(path),
            values(&[18, 4, 6]),
        ));
    }
    Ok(lines)
}

/// The names of a font with their kinds, English ones first.
fn names(file: &mut File, offset: u32) -> io::Result<Option<Vec<(u16, String)>>> {
    let mut head = [0; 12];
    file.seek(SeekFrom::Start(offset.into()))?;
    file.read_exact(&mut head)?;
    if !matches!(&head[..4], b"\0\x01\0\0" | b"OTTO" | b"true") {
        return Ok(None);
    }
    let mut tables = vec![0; 16 * u16_at(&head, 4).unwrap_or(0) as usize];
    file.read_exact(&mut tables)?;
    let Some(entry) = tables.chunks_exact(16).find(|table| &table[..4] == b"name") else {
        return Ok(None);
    };
    let (start, length) = (
        u32_at(entry, 8).unwrap_or(0),
        u32_at(entry, 12).unwrap_or(0),
    );
    let mut table = vec![0; (length as usize).min(NAMES_BYTES)];
    file.seek(SeekFrom::Start(start.into()))?;
    file.read_exact(&mut table)?;
    Ok(parse_names(&table))
}

fn parse_names(table: &[u8]) -> Option<Vec<(u16, String)>> {
    let count = u16_at(table, 2)? as usize;
    let strings = table.get(u16_at(table, 4)? as usize..)?;
    let mut names = Vec::new();
    for record in table.get(6..)?.chunks_exact(12).take(count) {
        let field = |index: usize| u16::from_be_bytes([record[2 * index], record[2 * index + 1]]);
        let (platform, encoding, language) = (field(0), field(1), field(2));
        let (length, start) = (field(4) as usize, field(5) as usize);
        let Some(bytes) = strings.get(start..start + length) else {
            continue;
        };
        let name = match (platform, encoding) {
            (0, _) | (3, 0 | 1 | 10) => {
                let units = bytes.chunks_exact(2);
                let units = units.map(|unit| u16::from_be_bytes([unit[0], unit[1]]));
                String::from_utf16(&units.collect::<Vec<_>>()).ok()
            }
            // Other characters of this encoding are rare, and then there are other names, too.
            (1, 0) if bytes.is_ascii() => String::from_utf8(bytes.to_vec()).ok(),
            _ => None,
        };
        if let Some(name) = name
            && !name.is_empty()
            && !name.contains(|character: char| character.is_control())
        {
            let english = matches!((platform, language), (3, 0x409) | (1, 0));
            names.push((!english, platform != 3, field(3), name));
        }
    }
    names.sort_by_key(|(foreign, other, ..)| (*foreign, *other));
    Some(
        names
            .into_iter()
            .map(|(_, _, kind, name)| (kind, name))
            .collect(),
    )
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let bytes = bytes.get(at..at + 2)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at + 4)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_read_from_a_font() {
        let utf16 = |text: &str| {
            text.encode_utf16()
                .flat_map(u16::to_be_bytes)
                .collect::<Vec<_>>()
        };
        let texts = [
            (3, 1, 0x412, 1, utf16("바탕")),
            (3, 1, 0x409, 1, utf16("Batang")),
            (1, 0, 0, 2, b"Regular".to_vec()),
            (3, 1, 0x409, 4, utf16("Batang Regular")),
            (1, 0, 0, 4, vec![0xff]),
        ];
        let mut name = Vec::new();
        let mut strings = Vec::new();
        for field in [0, texts.len() as u16, 6 + 12 * texts.len() as u16] {
            name.extend(field.to_be_bytes());
        }
        for (platform, encoding, language, kind, text) in texts {
            for field in [
                platform,
                encoding,
                language,
                kind,
                text.len() as u16,
                strings.len() as u16,
            ] {
                name.extend(field.to_be_bytes());
            }
            strings.extend(text);
        }
        name.extend(strings);
        let mut font = b"\0\x01\0\0\0\x01\0\0\0\0\0\0name\0\0\0\0".to_vec();
        font.extend(28u32.to_be_bytes());
        font.extend((name.len() as u32).to_be_bytes());
        font.extend(name);

        let directory = tempfile::tempdir().unwrap();
        let path = Utf8PathBuf::from_path_buf(directory.path().join("a.ttf")).unwrap();
        fs::write(&path, &font).unwrap();
        assert_eq!(
            describe(&path).unwrap(),
            format!(
                "{}\t0\t80\t100\t0\tBatang\x1f바탕\x1f\tRegular\x1f\tBatang Regular\x1f\n",
                to_guest(&path)
            )
        );
        fs::write(&path, &font[..40]).unwrap();
        assert!(describe(&path).unwrap_or_default().is_empty());

        // Checkpoints would end if the list looked newer than it is.
        let target = path.with_file_name("fonts.txt");
        let made = list(&target, &[]).unwrap();
        assert!(made.iter().any(|(path, _)| *path == target));
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(list(&target, &[]).unwrap(), made);
    }
}
