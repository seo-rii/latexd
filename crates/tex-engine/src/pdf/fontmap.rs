//! `pdftex.map`: which font program belongs to a TFM file.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// One entry of a font map.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FontMapEntry {
    pub ps_name: Option<String>,
    pub encoding_file: Option<String>,
    pub font_file: Option<String>,
    /// `<<file`: embed the whole font.
    pub full: bool,
    pub slant: f64,
    /// 1.0 unless `ExtendFont` is given.
    pub extend: f64,
}

/// Entries by TFM name. The text of large maps is parsed on demand.
#[derive(Debug, Clone, Default)]
pub struct FontMap {
    text: Arc<str>,
    lines: Arc<HashMap<Box<str>, (u32, u32)>>,
    pub(super) changes: BTreeMap<String, Option<FontMapEntry>>,
}

impl PartialEq for FontMap {
    fn eq(&self, other: &Self) -> bool {
        // The line index is derived from the text, which snapshots share.
        (Arc::ptr_eq(&self.text, &other.text) || self.text == other.text)
            && self.changes == other.changes
    }
}

/// pdfTeX reads the map when a command first needs it. This state belongs
/// to one job, including which entries and encodings have already been used.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct JobMap {
    pub map: FontMap,
    pub suppress_default: bool,
    pub used: BTreeSet<String>,
    /// Whether code 32 of each encoding used so far is named `/space`.
    pub encodings: BTreeMap<String, bool>,
    pub space_fonts: BTreeSet<i32>,
}

impl JobMap {
    /// Apply one item when it is read. The command can change entries up to
    /// their first use. Warnings must appear at this point in the transcript.
    pub fn change(&mut self, mode: char, line: &str, quiet: bool) -> Option<String> {
        let line = line.trim();
        if is_comment(line) {
            return None;
        }
        let name = line.split_whitespace().next()?;
        if matches!(mode, '+' | ' ') && self.map.lookup(name).is_some() {
            return (!quiet)
                .then(|| format!("fontmap entry for `{name}' already exists, duplicates ignored"));
        }
        if matches!(mode, '=' | '-') && self.used.contains(name) {
            return Some(format!(
                "fontmap entry for `{name}' has been used, replace/delete not allowed"
            ));
        }
        let entry = if mode == '-' {
            None
        } else {
            let entry = parse_line(line)?;
            for (key, value, limit) in [
                ("SlantFont", entry.slant, 1.0),
                ("ExtendFont", entry.extend, 2.0),
            ] {
                if value.abs() > limit {
                    return Some(format!(
                        "invalid entry for `{name}': {key} value too big: {value}"
                    ));
                }
            }
            Some(entry)
        };
        self.map.changes.insert(name.to_owned(), entry);
        None
    }
}

fn is_comment(line: &str) -> bool {
    line.is_empty() || line.starts_with(['%', '#', ';', '*'])
}

impl FontMap {
    pub fn new(data: &[u8]) -> Self {
        let text: Arc<str> = String::from_utf8_lossy(data).into();
        let mut lines = HashMap::new();
        let mut at = 0;
        for line in text.split_inclusive('\n') {
            let (start, end) = (at, at + line.len());
            at = end;
            if is_comment(line.trim()) {
                continue;
            }
            if let Some(name) = line.split_whitespace().next() {
                lines
                    .entry(name.into())
                    .or_insert((start as u32, end as u32));
            }
        }
        Self {
            text,
            lines: Arc::new(lines),
            changes: BTreeMap::new(),
        }
    }

    /// Adds entries as `\pdfmapline` and `\pdfmapfile` do. `mode` is the
    /// character before the text: `+` adds, `=` replaces and `-` deletes.
    pub fn change(&mut self, mode: char, line: &str) {
        let line = line.trim();
        if is_comment(line) {
            return;
        }
        let Some(name) = line.split_whitespace().next() else {
            return;
        };
        match mode {
            '-' => {
                self.changes.insert(name.to_owned(), None);
            }
            '+' if self.lookup(name).is_some() => {}
            _ => {
                if let Some(entry) = parse_line(line) {
                    self.changes.insert(name.to_owned(), Some(entry));
                }
            }
        }
    }

    pub fn lookup(&self, tfm: &str) -> Option<FontMapEntry> {
        if let Some(entry) = self.changes.get(tfm) {
            return entry.clone();
        }
        let &(start, end) = self.lines.get(tfm)?;
        parse_line(self.text[start as usize..end as usize].trim())
    }
}

fn parse_line(line: &str) -> Option<FontMapEntry> {
    let mut entry = FontMapEntry {
        extend: 1.0,
        ..FontMapEntry::default()
    };
    let mut rest = line.split_once(char::is_whitespace)?.1.trim_start();
    while !rest.is_empty() {
        if let Some(special) = rest.strip_prefix('"') {
            let (inside, after) = special.split_once('"')?;
            let mut last = 0.0;
            for word in inside.split_whitespace() {
                match word {
                    "SlantFont" => entry.slant = last,
                    "ExtendFont" => entry.extend = last,
                    _ => last = word.parse().unwrap_or(last),
                }
            }
            rest = after.trim_start();
            continue;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        rest = after.trim_start();
        if word.starts_with('<') {
            let mut name = word.trim_start_matches('<');
            let marks = word.len() - name.len();
            let encoding = name.starts_with('[') || name.ends_with(".enc");
            name = name.trim_start_matches('[');
            if name.is_empty() {
                // `< file` with a space.
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                name = &rest[..end];
                rest = rest[end..].trim_start();
            }
            if encoding || name.ends_with(".enc") {
                entry.encoding_file = Some(name.to_owned());
            } else {
                entry.font_file = Some(name.to_owned());
                entry.full = marks > 1;
            }
        } else if entry.ps_name.is_none() && word.parse::<i64>().is_err() {
            entry.ps_name = Some(word.to_owned());
        }
    }
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_give_file_encoding_and_transformation() {
        let map = FontMap::new(
            b"% comment\ncmr10 CMR10 <cmr10.pfb\n\
              ptmro8r NimbusRomNo9L-Regu \" .167 SlantFont TeXBase1Encoding ReEncodeFont \" <8r.enc <utmr8a.pfb\n\
              narrow Foo 4 \"0.82 ExtendFont\" <[x.enc <<foo.pfb\n\
              only-ps Times-Roman\n",
        );
        let cmr = map.lookup("cmr10").unwrap();
        assert_eq!(cmr.ps_name.as_deref(), Some("CMR10"));
        assert_eq!(
            (cmr.font_file.as_deref(), cmr.full),
            (Some("cmr10.pfb"), false)
        );
        assert_eq!((cmr.slant, cmr.extend), (0.0, 1.0));
        let slanted = map.lookup("ptmro8r").unwrap();
        assert_eq!(slanted.encoding_file.as_deref(), Some("8r.enc"));
        assert_eq!(slanted.slant, 0.167);
        let narrow = map.lookup("narrow").unwrap();
        assert_eq!(narrow.encoding_file.as_deref(), Some("x.enc"));
        assert_eq!((narrow.extend, narrow.full), (0.82, true));
        assert_eq!(map.lookup("only-ps").unwrap().font_file, None);
        assert_eq!(map.lookup("cmr12"), None);
    }

    #[test]
    fn map_lines_add_replace_and_delete() {
        let mut map = FontMap::new(b"a A <a.pfb\n");
        map.change('+', "a A <b.pfb");
        assert_eq!(map.lookup("a").unwrap().font_file.as_deref(), Some("a.pfb"));
        map.change('=', "a A <b.pfb");
        assert_eq!(map.lookup("a").unwrap().font_file.as_deref(), Some("b.pfb"));
        map.change('-', "a");
        assert_eq!(map.lookup("a"), None);
        map.change('+', "a A <c.pfb");
        assert_eq!(map.lookup("a").unwrap().font_file.as_deref(), Some("c.pfb"));
    }
}
