//! Finding fonts by name.

use std::io::{self, Cursor, Read, Seek};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::request::{FontPlace, fixed};
use crate::sfnt::{Directory, NameRecord, Source, i16_at, name_records, u16_at, u32_at};

/// The names and styles of the fonts of a machine or a project.
///
/// Names are looked up like XeTeX does it: first among the full names, then as
/// `Family-Style`, as a family name, and as a PostScript name. A member of the
/// family whose PostScript name is that of the family goes before its regular
/// member. If two fonts have the same PostScript name, the one that was added
/// first hides the other.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FontIndex {
    fonts: Vec<Entry>,
}

/// A font that a [`FontIndex`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFont {
    /// The path under which the font was added.
    pub path: String,
    /// The number of the font in a collection.
    pub index: u32,
    /// The full name, which `\fontname` shows.
    pub full_name: String,
    /// The size in scaled points for which the font was drawn, 10pt if the font
    /// does not say it.
    pub design_size: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    path: String,
    index: u32,
    postscript: String,
    full: Vec<String>,
    families: Vec<String>,
    styles: Vec<String>,
    weight: u16,
    width: u16,
    /// 1000 times the tangent of the italic angle.
    slant: i32,
    regular: bool,
    bold: bool,
    italic: bool,
    size: Option<OpticalSize>,
}

/// The parameters of the feature "size", in tenths of a PostScript point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct OpticalSize {
    design: u16,
    group: u16,
    from: u16,
    to: u16,
}

const TEN_POINTS: i32 = 10 << 16;

impl crate::Face {
    /// The optical design size in TeX scaled points. File requests bypass
    /// the name index but use the same GPOS parameters as named fonts.
    pub fn design_size(&self) -> i32 {
        let mut source = Source::new(Cursor::new(self.data()));
        let size = source
            .fonts()
            .ok()
            .and_then(|offsets| offsets.get(self.index() as usize).copied())
            .and_then(|offset| source.directory(offset).ok())
            .and_then(|directory| size_feature(&mut source, &directory).ok().flatten());
        size.map_or(TEN_POINTS, OpticalSize::design_size)
    }
}

impl FontIndex {
    /// Adds the fonts of a file, and says how many of them can be found by name.
    pub fn add(&mut self, path: &str, data: &[u8]) -> usize {
        self.add_from(path, Cursor::new(data)).unwrap_or(0)
    }

    /// Adds the fonts of a file without reading all of it.
    pub fn add_from(&mut self, path: &str, file: impl Read + Seek) -> io::Result<usize> {
        let mut source = Source::new(file);
        let mut added = 0;
        for (index, offset) in source.fonts()?.into_iter().enumerate() {
            let directory = source.directory(offset)?;
            let entry = Entry::read(&mut source, &directory)?;
            let Some(mut entry) = entry else { continue };
            entry.path = path.to_owned();
            entry.index = index as u32;
            self.fonts.push(entry);
            added += 1;
        }
        Ok(added)
    }

    /// Adds the font files of a directory and of those in it, sorted by path.
    /// What cannot be read is left out.
    pub fn add_directory(&mut self, directory: &Path) {
        self.visit_directory(directory, &mut std::collections::HashSet::new());
    }

    fn visit_directory(
        &mut self,
        directory: &Path,
        seen: &mut std::collections::HashSet<std::path::PathBuf>,
    ) {
        let Ok(canonical) = directory.canonicalize() else {
            return;
        };
        if !seen.insert(canonical) {
            return;
        }
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        let mut paths: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            let kind = path.extension().and_then(|extension| extension.to_str());
            if path.is_dir() {
                self.visit_directory(&path, seen);
            } else if kind.is_some_and(is_font_extension)
                && path.is_file()
                && let (Some(name), Ok(file)) = (path.to_str(), std::fs::File::open(&path))
            {
                let _ = self.add_from(name, file);
            }
        }
    }

    /// The number of fonts.
    pub fn len(&self) -> usize {
        self.fonts.len()
    }

    /// Whether there are no fonts.
    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty()
    }

    /// The font for a request, or `None` for a file or an unknown name. `size` is
    /// the size of the font in scaled points, or 0 if the document gives none.
    pub fn find_place(&self, place: &FontPlace, size: i32) -> Option<FoundFont> {
        let FontPlace::Name {
            name,
            bold,
            italic,
            optical_size,
        } = place
        else {
            return None;
        };
        let size = optical_size.map_or(size, fixed);
        self.find(name, *bold, *italic, size)
    }

    /// The font with a name, or the bold and italic member of its family, drawn
    /// for a size in scaled points (0: any size).
    pub fn find(&self, name: &str, bold: bool, italic: bool, size: i32) -> Option<FoundFont> {
        let visible = self.visible();
        let (mut font, family) = look_up(&visible, name)?;
        let members = members(&visible, font, family);
        if italic {
            font = italic_member(&members, font);
        }
        if bold {
            font = bold_member(&members, font);
        }
        if size > 0 {
            font = member_for_size(&members, font, size);
        }
        Some(FoundFont {
            path: font.path.clone(),
            index: font.index,
            full_name: font.full[0].clone(),
            design_size: font.size.map_or(TEN_POINTS, OpticalSize::design_size),
        })
    }

    fn visible(&self) -> Vec<&Entry> {
        let mut names = std::collections::HashSet::new();
        let fonts = self.fonts.iter();
        fonts
            .filter(|font| names.insert(font.postscript.as_str()))
            .collect()
    }
}

pub(crate) fn is_font_extension(extension: &str) -> bool {
    ["otf", "ttf", "ttc", "otc"]
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
}

/// The font with a name, and the family if it was found through it.
fn look_up<'a, 'n>(fonts: &[&'a Entry], name: &'n str) -> Option<(&'a Entry, Option<&'n str>)> {
    let contains = |names: &[String], name: &str| names.iter().any(|other| other == name);
    if let Some(font) = fonts.iter().find(|font| contains(&font.full, name)) {
        return Some((font, None));
    }
    if let Some((family, style)) = name.split_once('-') {
        let mut fonts = fonts.iter();
        let found =
            fonts.find(|font| contains(&font.families, family) && contains(&font.styles, style));
        if let Some(font) = found {
            return Some((font, None));
        }
    }
    let family = || {
        let fonts = fonts.iter().copied();
        fonts.filter(|font| contains(&font.families, name))
    };
    let named = |font: &&Entry| font.postscript == name;
    let member = family().find(named);
    if let Some(font) = member.or_else(|| regular_member(&by_style(family()))) {
        return Some((font, Some(name)));
    }
    Some((fonts.iter().copied().find(named)?, None))
}

/// The fonts of a family in the order of their style names, of which the first
/// font with each name counts.
fn by_style<'a>(fonts: impl Iterator<Item = &'a Entry>) -> Vec<&'a Entry> {
    let mut styles: Vec<(&str, &Entry)> = Vec::new();
    for font in fonts {
        for style in &font.styles {
            if !styles.iter().any(|(name, _)| name == style) {
                styles.push((style, font));
            }
        }
    }
    styles.sort_by_key(|(name, _)| *name);
    styles.into_iter().map(|(_, font)| font).collect()
}

fn members<'a>(fonts: &[&'a Entry], font: &Entry, family: Option<&str>) -> Vec<&'a Entry> {
    let own = &font.families[0];
    let has = |other: &Entry, name: &str| other.families.iter().any(|family| family == name);
    by_style(
        fonts
            .iter()
            .copied()
            .filter(|other| has(other, own) && family.is_none_or(|family| has(other, family))),
    )
}

/// The first of the fonts for which the value is the smallest.
fn nearest<'a>(
    fonts: impl IntoIterator<Item = &'a Entry>,
    distance: impl Fn(&Entry) -> i32,
) -> Option<&'a Entry> {
    fonts.into_iter().min_by_key(|font| distance(font))
}

impl Entry {
    fn distance(&self, weight: i32, width: i32, slant: i32) -> i32 {
        let width = (i32::from(self.width) - width).abs();
        let width = if width < 10 { 200 * width } else { width };
        (i32::from(self.weight) - weight).abs() + width + 2 * (self.slant - slant).abs()
    }

    /// The distance that counts if only the flags of a font tell its style.
    fn flat_distance(&self, other: &Entry) -> i32 {
        let width = (i32::from(self.width) - i32::from(other.width)).abs();
        (i32::from(self.weight) - i32::from(other.weight)).abs() + 50 * width
    }
}

fn regular_member<'a>(fonts: &[&'a Entry]) -> Option<&'a Entry> {
    let mut regular = fonts.iter().filter(|font| font.regular);
    let first = regular.next();
    if first.is_some() && regular.all(|font| std::ptr::eq(*font, *first.unwrap())) {
        return first.copied();
    }
    for name in ["Regular", "Plain", "Normal", "Roman"] {
        let mut fonts = fonts.iter();
        if let Some(font) = fonts.find(|font| font.styles.iter().any(|style| style == name)) {
            return Some(font);
        }
    }
    let all = fonts.iter().copied();
    first
        .copied()
        .or_else(|| nearest(all, |font| font.distance(80, 100, 0)))
}

fn italic_member<'a>(fonts: &[&'a Entry], font: &'a Entry) -> &'a Entry {
    let one_weight = fonts.iter().all(|other| other.weight == font.weight);
    // In a family with a single weight, the flags tell bold fonts from others.
    let flagged =
        |other: &&'a Entry| other.italic != font.italic && !(one_weight && other.bold != font.bold);
    let by_flag = || {
        let fonts = fonts.iter().copied().filter(flagged);
        nearest(fonts, |other| other.flat_distance(font))
    };
    let (weight, width) = (i32::from(font.weight), i32::from(font.width));
    let with_slant = |slant| {
        let found = nearest(fonts.iter().copied(), |other| {
            other.distance(weight, width, slant)
        });
        let found = found.unwrap_or(font);
        match one_weight && found.bold != font.bold {
            true => by_flag().unwrap_or(found),
            false => found,
        }
    };
    let slants = || fonts.iter().map(|other| other.slant);
    let (least, most) = (slants().min(), slants().max());
    for slant in [most, least].into_iter().flatten() {
        if slant != font.slant {
            let found = with_slant(slant);
            if !std::ptr::eq(found, font) {
                return found;
            }
        }
    }
    by_flag().unwrap_or(font)
}

fn bold_member<'a>(fonts: &[&'a Entry], font: &'a Entry) -> &'a Entry {
    let weights = || fonts.iter().map(|other| i32::from(other.weight));
    let weight = i32::from(font.weight);
    let (least, most) = (
        weights().min().unwrap_or(weight),
        weights().max().unwrap_or(weight),
    );
    let all = || fonts.iter().copied();
    let mut found = font;
    if weight < most {
        let weight = weight + (most - least) / 2 + 1;
        let width = i32::from(font.width);
        let nearby = nearest(all(), |other| other.distance(weight, width, font.slant));
        found = nearby.unwrap_or(font);
        let one_slant = fonts.iter().all(|other| other.slant == font.slant);
        if one_slant && found.italic != font.italic {
            let same = all().filter(|other| other.italic == font.italic);
            found = nearest(same, |other| other.flat_distance(found)).unwrap_or(font);
        }
    }
    if std::ptr::eq(found, font) && !font.bold {
        let mut same = all().filter(|other| other.bold && other.italic == font.italic);
        found = same.next().unwrap_or(font);
    }
    found
}

impl OpticalSize {
    fn design_size(self) -> i32 {
        fixed(f64::from(self.design) / 10.0 * 72.27 / 72.0)
    }

    /// How far a size in tenths of a PostScript point is from the range.
    fn distance(self, size: f64) -> f64 {
        let (from, to) = (f64::from(self.from), f64::from(self.to));
        (from - size).max(size - to).max(0.0)
    }
}

fn member_for_size<'a>(fonts: &[&'a Entry], font: &'a Entry, size: i32) -> &'a Entry {
    let Some(range) = font.size.filter(|range| range.group != 0) else {
        return font;
    };
    let size = f64::from(size) / 65536.0 * 10.0 * 72.0 / 72.27;
    let mut best = (range.distance(size), font);
    for other in fonts {
        if let Some(other_range) = other.size
            && other_range.group == range.group
            && other_range.distance(size) < best.0
        {
            best = (other_range.distance(size), other);
        }
    }
    best.1
}

impl Entry {
    fn read<R: Read + Seek>(
        source: &mut Source<R>,
        directory: &Directory,
    ) -> io::Result<Option<Self>> {
        // Fonts that have only bitmaps are of no use.
        if ![b"glyf", b"CFF ", b"CFF2"]
            .iter()
            .any(|tag| directory.find(tag).is_some())
        {
            return Ok(None);
        }
        let names = source.table(directory.find(b"name"), 1 << 20)?;
        let names = name_records(&names);
        let Some(postscript) = postscript_name(&names) else {
            return Ok(None);
        };
        let first_of = |ids: [u16; 2]| {
            let found = ids.map(|id| texts(&names, id));
            let [first, second] = found;
            if first.is_empty() { second } else { first }
        };
        let mut full = texts(&names, 4);
        if full.is_empty() {
            full.push(postscript.clone());
        }
        let families = first_of([16, 1]);
        let styles = first_of([17, 2]);
        let mut entry = Self {
            path: String::new(),
            index: 0,
            postscript,
            full,
            families: if styles.is_empty() {
                Vec::new()
            } else {
                families
            },
            styles,
            weight: 80,
            width: 100,
            slant: 0,
            regular: false,
            bold: false,
            italic: false,
            size: size_feature(source, directory)?,
        };
        if entry.families.is_empty() {
            entry.families.push(String::new());
        }
        let os2 = source.table(directory.find(b"OS/2"), 64)?;
        if let (Some(weight), Some(width)) = (u16_at(&os2, 4), u16_at(&os2, 6)) {
            let flags = u16_at(&os2, 62).unwrap_or(0);
            (entry.weight, entry.width) = (weight, width);
            entry.italic = flags & 1 != 0;
            entry.bold = flags & 1 << 5 != 0;
            entry.regular = flags & 1 << 6 != 0;
        }
        let head = source.table(directory.find(b"head"), 54)?;
        let style = u16_at(&head, 44).unwrap_or(0);
        entry.bold |= style & 1 != 0;
        entry.italic |= style & 2 != 0;
        let post = source.table(directory.find(b"post"), 32)?;
        let angle = u32_at(&post, 4).unwrap_or(0) as i32;
        let angle = (f64::from(-angle) / 65536.0).to_radians();
        entry.slant = (angle.tan() * 1000.0) as i32;
        Ok(Some(entry))
    }
}

/// The different texts of the records with an id that are in Unicode or, for the
/// Macintosh, in English and Mac Roman. The latter come first.
fn texts(names: &[NameRecord], id: u16) -> Vec<String> {
    let usable = |name: &&NameRecord| {
        name.id == id && !name.text.is_empty() && (name.platform != 1 || name.language == 0)
    };
    let (mac, other): (Vec<&NameRecord>, Vec<&NameRecord>) = names
        .iter()
        .filter(usable)
        .partition(|name| name.platform == 1);
    let mut texts: Vec<String> = Vec::new();
    for name in mac.into_iter().chain(other) {
        if !texts.contains(&name.text) {
            texts.push(name.text.clone());
        }
    }
    texts
}

fn postscript_name(names: &[NameRecord]) -> Option<String> {
    let find = |platform: u16, english: u16| {
        let mut names = names
            .iter()
            .filter(move |name| name.id == 6 && name.platform == platform && name.encoding <= 1);
        let first = names.next()?;
        // Of several English names the last one counts.
        let mut english = std::iter::once(first)
            .chain(names)
            .filter(|name| name.language == english);
        english.next_back().or(Some(first))
    };
    let name = find(3, 0x409).or_else(|| find(1, 0))?;
    let valid = |c: &char| c.is_ascii_graphic() && !"(){}[]<>/%".contains(*c);
    let name: String = name.text.chars().filter(valid).collect();
    (!name.is_empty()).then_some(name)
}

/// The parameters of the feature "size" of the table GPOS.
fn size_feature<R: Read + Seek>(
    source: &mut Source<R>,
    directory: &Directory,
) -> io::Result<Option<OpticalSize>> {
    let Some(table) = directory.find(b"GPOS") else {
        return Ok(None);
    };
    let table = u64::from(table.offset);
    let Some(list) = source.u16(table + 6)? else {
        return Ok(None);
    };
    let list = table + u64::from(list);
    let count = usize::from(source.u16(list)?.unwrap_or(0));
    let records = source.bytes(list + 2, 6 * count)?.to_vec();
    for record in records
        .as_chunks::<6>()
        .0
        .iter()
        .filter(|record| record[..4] == *b"size")
    {
        let feature = u64::from(u16_at(record, 4).unwrap_or(0));
        let Some(offset) = source.u16(list + feature)? else {
            continue;
        };
        // Old fonts measure the offset from the list of features.
        for start in [list + feature, list] {
            let parameters = source.bytes(start + u64::from(offset), 10)?;
            if offset != 0
                && let Some(size) = OpticalSize::read(parameters)
            {
                return Ok(Some(size));
            }
        }
    }
    Ok(None)
}

impl OpticalSize {
    fn read(data: &[u8]) -> Option<Self> {
        let field = |at: usize| u16_at(data, 2 * at);
        let size = Self {
            design: field(0)?,
            group: field(1)?,
            from: field(3)?,
            to: field(4)?,
        };
        let name = i16_at(data, 4)?;
        let single = size.group == 0 && name == 0 && size.from == 0 && size.to == 0;
        let valid = single || ((size.from..=size.to).contains(&size.design) && name >= 256);
        (size.design != 0 && valid).then_some(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sfnt::Tag;

    /// A font with the tables that the index reads, and no glyphs.
    struct TestFont<'a> {
        /// Platform, language, id and text of the names.
        names: Vec<(u16, u16, u16, &'a str)>,
        weight: u16,
        width: u16,
        flags: u16,
        style: u16,
        angle: i32,
        size: Option<[u16; 5]>,
        outlines: &'a [u8; 4],
    }

    impl<'a> TestFont<'a> {
        fn new(family: &'a str, style: &'a str, full: &'a str, postscript: &'a str) -> Self {
            let name = |id, text| (3, 0x409, id, text);
            Self {
                names: vec![
                    name(1, family),
                    name(2, style),
                    name(4, full),
                    name(6, postscript),
                ],
                weight: 400,
                width: 5,
                flags: 0,
                style: 0,
                angle: 0,
                size: None,
                outlines: b"glyf",
            }
        }

        fn weight(mut self, weight: u16) -> Self {
            self.weight = weight;
            self
        }

        fn angle(mut self, angle: i32) -> Self {
            self.angle = angle;
            self
        }

        fn size(mut self, design: u16, from: u16, to: u16) -> Self {
            self.size = Some([design, 1, 256, from, to]);
            self
        }

        fn tables(&self) -> Vec<(Tag, Vec<u8>)> {
            let words = |words: &[u16]| -> Vec<u8> {
                words.iter().flat_map(|word| word.to_be_bytes()).collect()
            };
            let mut records = Vec::new();
            let mut texts = Vec::new();
            for (platform, language, id, text) in &self.names {
                let bytes = match platform {
                    1 => text.as_bytes().to_vec(),
                    _ => words(&text.encode_utf16().collect::<Vec<u16>>()),
                };
                let encoding = u16::from(*platform == 3);
                let place = [bytes.len() as u16, texts.len() as u16];
                records.extend([*platform, encoding, *language, *id, place[0], place[1]]);
                texts.extend(bytes);
            }
            let count = self.names.len() as u16;
            let mut name = words(&[0, count, 6 + 12 * count]);
            name.extend(words(&records));
            name.extend(texts);
            let mut os2 = [0; 39];
            (os2[2], os2[3], os2[31]) = (self.weight, self.width, self.flags);
            let mut head = [0; 27];
            head[22] = self.style;
            let mut post = vec![0, 3, 0, 0];
            post.extend((self.angle * 65536).to_be_bytes());
            post.extend([0; 24]);
            let mut tables = vec![
                (Tag(*b"OS/2"), words(&os2)),
                (Tag(*self.outlines), vec![0]),
                (Tag(*b"head"), words(&head)),
                (Tag(*b"name"), name),
                (Tag(*b"post"), post),
            ];
            if let Some(size) = self.size {
                let mut gpos = words(&[1, 0, 10, 12, 26, 0, 1]);
                gpos.extend(b"size");
                gpos.extend(words(&[8, 4, 0]));
                gpos.extend(words(&size));
                tables.insert(0, (Tag(*b"GPOS"), gpos));
            }
            tables
        }

        fn data(&self) -> Vec<u8> {
            collection(&[self])[16..].to_vec()
        }
    }

    /// A collection; of one font, the font without the head is a file as well.
    fn collection(fonts: &[&TestFont]) -> Vec<u8> {
        let single = fonts.len() == 1;
        let mut data = b"ttcf\0\x01\0\0".to_vec();
        data.extend((fonts.len() as u32).to_be_bytes());
        let mut offsets = Vec::new();
        let mut body = Vec::new();
        let start = 12 + 4 * fonts.len();
        for font in fonts {
            offsets.extend(((start + body.len()) as u32).to_be_bytes());
            let tables = font.tables();
            let from = if single { 0 } else { start };
            let mut place = from + body.len() + 12 + 16 * tables.len();
            body.extend([0, 1, 0, 0]);
            body.extend((tables.len() as u16).to_be_bytes());
            body.extend([0; 6]);
            for (tag, table) in &tables {
                body.extend(tag.0);
                body.extend([0; 4]);
                body.extend((place as u32).to_be_bytes());
                body.extend((table.len() as u32).to_be_bytes());
                place += table.len();
            }
            for (_, table) in tables {
                body.extend(table);
            }
        }
        data.extend(offsets);
        data.extend(body);
        data
    }

    fn index(fonts: &[TestFont]) -> FontIndex {
        let mut index = FontIndex::default();
        for (number, font) in fonts.iter().enumerate() {
            index.add(&number.to_string(), &font.data());
        }
        index
    }

    /// The number of the font that a request finds at a size in points.
    fn found(index: &FontIndex, request: &str, size: f64) -> Option<usize> {
        let place = crate::FontRequest::parse(request).unwrap().place;
        let font = index.find_place(&place, fixed(size))?;
        font.path.parse().ok()
    }

    #[test]
    fn names_are_looked_up_in_the_order_of_xetex() {
        let index = index(&[
            TestFont::new("X", "Regular", "F0", "P0"),
            TestFont::new("Y", "Regular", "X", "P1"),
            TestFont::new("Z", "Regular", "F2", "X"),
            TestFont::new("C", "Regular", "F3", "P3"),
            TestFont::new("D", "Regular", "F4", "C"),
            TestFont::new("E", "Bold", "F5", "P5").weight(700),
            TestFont::new("G", "Regular", "F6", "E-Bold"),
            TestFont::new("A", "Aaa", "F7", "P7"),
            TestFont::new("A", "Bbb", "F8", "A").weight(500),
        ]);
        let at = |name| found(&index, name, 10.0);
        assert_eq!(at("X"), Some(1), "full names go first");
        assert_eq!(at("C"), Some(3), "families go before PostScript names");
        assert_eq!(
            at("E-Bold"),
            Some(5),
            "Family-Style goes before PostScript names"
        );
        assert_eq!(at("A"), Some(8), "the member with the name of the family");
        assert_eq!((at("P7"), at("F7")), (Some(7), Some(7)));
        assert_eq!((at("E Bold"), at("x")), (None, None));
    }

    #[test]
    fn bold_and_italic_members_are_the_nearest_ones() {
        let index = index(&[
            TestFont::new("F", "Regular", "F0", "P0"),
            TestFont::new("F", "Italic", "F1", "P1").angle(-10),
            TestFont::new("F", "Medium", "F2", "P2").weight(500),
            TestFont::new("F", "Bold", "F3", "P3").weight(700),
            TestFont::new("F", "Bold Italic", "F4", "P4")
                .weight(700)
                .angle(-10),
            TestFont::new("F", "Thin", "F5", "P5").weight(100),
        ]);
        for (request, expected) in [
            ("F", 0),
            ("F/B", 3),
            ("F/I", 1),
            ("F/BI", 4),
            ("P5/B", 0),
            ("F3/I", 4),
            ("F-Italic/B", 4),
        ] {
            assert_eq!(found(&index, request, 10.0), Some(expected), "{request}");
        }
    }

    #[test]
    fn flags_tell_the_style_if_weight_and_angle_do_not() {
        let mut fonts = [
            TestFont::new("F", "Regular", "F0", "P0"),
            TestFont::new("F", "Italic", "F1", "P1"),
            TestFont::new("F", "Bold", "F2", "P2"),
            TestFont::new("F", "Bold Italic", "F3", "P3"),
        ];
        for (style, font) in [0, 2, 1, 3].into_iter().zip(&mut fonts) {
            font.style = style;
        }
        let index = index(&fonts);
        let all = ["F", "F/I", "F/B", "F/BI"].map(|request| found(&index, request, 10.0));
        assert_eq!(all, [Some(0), Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn the_regular_member_has_a_flag_or_a_known_name() {
        let named = |style| {
            let other = TestFont::new("F", "Aaa", "F0", "P0").weight(80);
            index(&[other, TestFont::new("F", style, "F1", "P1").weight(900)])
        };
        for style in ["Regular", "Plain", "Normal", "Roman"] {
            assert_eq!(found(&named(style), "F", 10.0), Some(1), "{style}");
        }
        for style in ["Book", "regular", "Medium"] {
            assert_eq!(found(&named(style), "F", 10.0), Some(0), "{style}");
        }
        let mut flagged = TestFont::new("F", "Zzz", "F1", "P1").weight(900);
        flagged.flags = 1 << 6;
        let index = index(&[TestFont::new("F", "Regular", "F0", "P0"), flagged]);
        assert_eq!(found(&index, "F", 10.0), Some(1));
    }

    #[test]
    fn optical_sizes_are_in_postscript_points() {
        let index = index(&[
            TestFont::new("F", "Regular", "F0", "P0").size(100, 95, 140),
            TestFont::new("F", "Caption", "F1", "P1").size(80, 60, 95),
            TestFont::new("F", "Display", "F2", "P2").size(300, 140, 800),
        ]);
        for (request, size, expected) in [
            ("F", 10.0, 0),
            ("F", 9.5356, 1),
            ("F", 9.5357, 0),
            ("F", 5.0, 1),
            ("F", 14.1, 2),
            ("F/S=8", 20.0, 1),
            ("P2", 10.0, 0),
            ("P2", 0.0, 2),
        ] {
            assert_eq!(
                found(&index, request, size),
                Some(expected),
                "{request} {size}"
            );
        }
        assert_eq!(
            index.find("P1", false, false, 0).unwrap().design_size,
            526_254
        );
    }

    #[test]
    fn typographic_and_localized_names_count() {
        let mut font = TestFont::new("Old Family", "Regular", "Full", "PS Name(1)");
        font.names.extend([
            (3, 0x409, 16, "Family"),
            (3, 0x411, 16, "ファミリー"),
            (3, 0x409, 17, "Light"),
            (1, 0, 4, "Mac Full"),
            (1, 5, 4, "Other"),
        ]);
        let index = index(&[font]);
        for name in [
            "Family",
            "ファミリー",
            "Family-Light",
            "ファミリー-Light",
            "Full",
            "PSName1",
        ] {
            assert_eq!(found(&index, name, 0.0), Some(0), "{name}");
        }
        for name in ["Old Family", "Family-Regular", "Other"] {
            assert_eq!(found(&index, name, 0.0), None, "{name}");
        }
        let full = index.find("Family", false, false, 0).unwrap().full_name;
        assert_eq!(full, "Mac Full");
    }

    #[test]
    fn collections_have_several_fonts() {
        let fonts = [
            TestFont::new("A", "Regular", "A Regular", "A"),
            TestFont::new("B", "Regular", "B Regular", "B"),
        ];
        let mut bitmaps = TestFont::new("C", "Regular", "C Regular", "C");
        bitmaps.outlines = b"CBDT";
        let mut index = FontIndex::default();
        let data = collection(&[&fonts[0], &bitmaps, &fonts[1]]);
        assert_eq!(index.add("all.ttc", &data), 2);
        let font = index.find("B", false, false, 0).unwrap();
        assert_eq!((font.path.as_str(), font.index), ("all.ttc", 2));
        assert_eq!(font.design_size, 10 << 16);
        assert_eq!(index.find("C", false, false, 0), None);
        let text = serde_json::to_string(&index).unwrap();
        assert_eq!(serde_json::from_str::<FontIndex>(&text).unwrap(), index);
    }

    #[test]
    fn damaged_files_are_left_out() {
        let data = TestFont::new("F", "Regular", "F0", "P0")
            .size(100, 95, 140)
            .data();
        for length in 0..data.len() {
            FontIndex::default().add("cut", &data[..length]);
        }
        let mut index = FontIndex::default();
        assert_eq!(index.add("text", b"no font at all"), 0);
        assert_eq!(index.add("text", b"ttcf\0\x01\0\0\xff\xff\xff\xff"), 0);
        assert!(index.is_empty());
    }
}
