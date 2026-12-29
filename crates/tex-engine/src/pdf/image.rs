//! Images: natural size, and conversion to PDF image or form objects.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;

use super::writer::{PdfWriter, compress, number};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Pdf,
}

/// Which box of a PDF page counts, with the numbers of `\pdfpagebox`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PageBox {
    Media = 1,
    Crop = 2,
    Bleed = 3,
    Trim = 4,
    Art = 5,
}

impl PageBox {
    pub fn from_number(number: i32) -> Option<Self> {
        [Self::Media, Self::Crop, Self::Bleed, Self::Trim, Self::Art]
            .into_iter()
            .find(|&which| which as i32 == number)
    }

    fn key(self) -> &'static [u8] {
        match self {
            Self::Media => b"MediaBox",
            Self::Crop => b"CropBox",
            Self::Bleed => b"BleedBox",
            Self::Trim => b"TrimBox",
            Self::Art => b"ArtBox",
        }
    }
}

/// Everything known about an image file.
#[derive(Clone)]
pub struct ImageInfo {
    pub path: Arc<str>,
    pub kind: ImageKind,
    pub data: Arc<[u8]>,
    /// Pixels, or PDF units for a page.
    pub width: f64,
    pub height: f64,
    /// Dots per inch; 0 when the file does not say.
    pub x_res: i32,
    pub y_res: i32,
    pub color_depth: i32,
    pub pages: i32,
    pub page: i32,
    /// The chosen box of a PDF page.
    pub bbox: [f64; 4],
    /// `/Rotate` of a PDF page.
    pub rotate: i32,
    /// Major and minor version in the first line of a PDF file.
    pub version: (i32, i32),
    /// The page group that an image brings to the page which uses it first.
    pub group: Option<GroupKind>,
    /// A PNG file whose data pdfTeX uses as it is. It decodes some that need no change.
    pub copied: bool,
    document: Option<Arc<lopdf::Document>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    /// `/Group` of an included page.
    Page,
    /// Transparent bitmaps need a group in which colors are blended.
    Bitmap,
}

impl std::fmt::Debug for ImageInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ImageInfo({}, {:?}, {}x{})",
            self.path, self.kind, self.width, self.height
        )
    }
}

impl PartialEq for ImageInfo {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.page == other.page
            && self.bbox == other.bbox
            && self.data == other.data
    }
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn be16(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        data.get(at..at + 2)?.try_into().ok()?,
    )))
}

/// Chunks of a PNG file: kind and contents.
pub(crate) fn png_chunks(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut at = 8;
    std::iter::from_fn(move || {
        let length = be32(data, at)? as usize;
        let kind = data.get(at + 4..at + 8)?;
        let body = data.get(at + 8..(at + 8).checked_add(length)?)?;
        at += 12 + length;
        Some((kind, body))
    })
}

/// Image size, components and bits of a JPEG file, and its resolution.
struct JpegHeader {
    width: u32,
    height: u32,
    bits: u8,
    components: u8,
    x_res: i32,
    y_res: i32,
    adobe: bool,
}

/// The resolution in the first segment of a JPEG file. pdfTeX looks at no other one.
fn jpeg_resolution(data: &[u8]) -> (i32, i32) {
    let segment = be16(data, 4).and_then(|length| data.get(6..4 + length as usize));
    let Some(body) = segment else {
        return (0, 0);
    };
    match data[3] {
        0xE0 if body.starts_with(b"JFIF\0") && body.len() >= 12 => {
            let read = |at: usize| be16(body, at).map_or(0, |value| value as i32);
            let (x, y) = match (read(8), read(10)) {
                (0, y) => (y, y),
                (x, 0) => (x, x),
                both => both,
            };
            match body[7] {
                1 => (x, y),
                2 => (x * 254 / 100, y * 254 / 100),
                _ => (0, 0),
            }
        }
        0xE1 if body.starts_with(b"Exif\0\0") => exif_resolution(&body[6..]),
        _ => (0, 0),
    }
}

/// The resolution in Exif data, 72 where there is none.
fn exif_resolution(data: &[u8]) -> (i32, i32) {
    let little = data.starts_with(b"II");
    let read = |at: usize, length: usize| {
        let bytes = data.get(at..at.checked_add(length)?)?;
        let push = |value: u32, byte: &u8| value << 8 | u32::from(*byte);
        Some(if little {
            bytes.iter().rev().fold(0, push)
        } else {
            bytes.iter().fold(0, push)
        })
    };
    let (mut sizes, mut centimeters) = ([None, None], false);
    let mut entries = || {
        let start = read(4, 4)? as usize;
        for entry in (0..read(start, 2)? as usize).map(|index| start + 2 + 12 * index) {
            let tag = read(entry, 2)?;
            match (tag, read(entry + 2, 2)?) {
                (282 | 283, 5) => {
                    let value = read(entry + 8, 4)? as usize;
                    let (above, below) = (read(value, 4)?, read(value + 4, 4)?);
                    if below != 0 {
                        sizes[tag as usize - 282] = Some(f64::from(above) / f64::from(below));
                    }
                }
                (296, 3) => centimeters = read(entry + 8, 2)? == 3,
                _ => {}
            }
        }
        Some(())
    };
    entries();
    let unit = if centimeters { 2.54 } else { 1.0 };
    let [x, y] = sizes.map(|size| size.map_or(72, |size| (size * unit) as i32));
    (x, y)
}

fn jpeg_header(data: &[u8]) -> Option<JpegHeader> {
    let (x_res, y_res) = jpeg_resolution(data);
    let (mut at, mut adobe) = (2, false);
    loop {
        while *data.get(at)? != 0xFF {
            at += 1;
        }
        while *data.get(at)? == 0xFF {
            at += 1;
        }
        let marker = data[at];
        at += 1;
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        let length = be16(data, at)? as usize;
        let body = data.get(at + 2..at.checked_add(length)?)?;
        match marker {
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                return Some(JpegHeader {
                    bits: *body.first()?,
                    height: be16(body, 1)?,
                    width: be16(body, 3)?,
                    components: *body.get(5)?,
                    x_res,
                    y_res,
                    adobe,
                });
            }
            0xEE if body.starts_with(b"Adobe") => adobe = true,
            0xD9 | 0xDA => return None,
            _ => {}
        }
        at += length;
    }
}

/// Reads a file, also one with wrong offsets in its table of objects or with wrong
/// lengths of its streams.
fn load_document(data: &[u8]) -> Result<lopdf::Document, lopdf::Error> {
    let complete = |document: &lopdf::Document| {
        let mut contents = document
            .get_pages()
            .into_values()
            .flat_map(|page| document.get_page_contents(page));
        contents.all(|stream| document.objects.contains_key(&stream))
    };
    let first = lopdf::Document::load_mem(data);
    if first.as_ref().is_ok_and(complete) {
        return first;
    }
    match written_again(data).map(|data| lopdf::Document::load_mem(&data)) {
        Some(Ok(document)) if complete(&document) => Ok(document),
        _ => first,
    }
}

fn find(data: &[u8], text: &[u8], from: usize) -> Option<usize> {
    let rest = data.get(from..)?;
    let at = rest.windows(text.len()).position(|window| window == text)?;
    Some(from + at)
}

/// Collects the objects of a file by their text `N G obj`, corrects the lengths of
/// the streams and writes a new table. The last object with a number counts.
fn written_again(data: &[u8]) -> Option<Vec<u8>> {
    let number_before = |end: usize| {
        let digits = data[..end].iter().rev();
        let start = end - digits.take_while(|byte| byte.is_ascii_digit()).count();
        let number = std::str::from_utf8(&data[start..end]).ok()?.parse::<u32>();
        Some((start, number.ok()?))
    };
    let mut objects = BTreeMap::new();
    let mut at = 0;
    while let Some(word) = find(data, b" obj", at) {
        at = word + 4;
        let Some((space, generation)) = number_before(word) else {
            continue;
        };
        let Some((_, number)) = space.checked_sub(1).and_then(number_before) else {
            continue;
        };
        let end = find(data, b"endobj", at).unwrap_or(data.len());
        let body = match find(data, b"stream", at).filter(|&stream| stream < end) {
            None => data[at..end].to_vec(),
            Some(stream) => {
                let mut start = stream + 6;
                start += usize::from(data.get(start) == Some(&b'\r'));
                start += usize::from(data.get(start) == Some(&b'\n'));
                let end = find(data, b"endstream", start)?;
                let contents = &data[start..end];
                let body = with_length(&data[at..stream], contents.len())?;
                at = end;
                [&body, &b"stream\n"[..], contents, b"endstream\n"].concat()
            }
        };
        objects.insert(number, (generation, body));
    }
    let root = data.windows(5).rposition(|text| text == b"/Root")? + 5;
    let root: String = std::str::from_utf8(data.get(root..data.len().min(root + 40))?)
        .ok()?
        .split_ascii_whitespace()
        .take(2)
        .flat_map(|word| [word, " "])
        .collect();
    let version = pdf_version(data);
    let mut out = format!("%PDF-{}.{}\n", version.0.max(1), version.1).into_bytes();
    let mut table = String::from("xref\n0 1\n0000000000 65535 f \n");
    for (number, (generation, body)) in &objects {
        let _ = write!(table, "{number} 1\n{:010} {generation:05} n \n", out.len());
        out.extend_from_slice(format!("{number} {generation} obj").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"endobj\n");
    }
    let (start, size) = (out.len(), objects.keys().last()? + 1);
    let _ = write!(
        table,
        "trailer\n<< /Size {size} /Root {root}R >>\nstartxref\n{start}\n%%EOF\n"
    );
    out.extend_from_slice(table.as_bytes());
    Some(out)
}

/// The dictionary of a stream with another `/Length`.
fn with_length(dictionary: &[u8], length: usize) -> Option<Vec<u8>> {
    let mut at = 0;
    loop {
        let start = find(dictionary, b"/Length", at)? + 7;
        let value: &[u8] = &dictionary[start..];
        let blank = |byte: &u8| byte.is_ascii_whitespace();
        if value.first().is_some_and(blank) {
            // A number, or a reference such as `8 0 R`.
            let digits = |byte: &u8| byte.is_ascii_digit() || byte.is_ascii_whitespace();
            let mut end = start + value.iter().take_while(|byte| digits(byte)).count();
            end += usize::from(dictionary.get(end) == Some(&b'R'));
            let length = format!(" {length} ");
            let parts = [&dictionary[..start], length.as_bytes(), &dictionary[end..]];
            return Some(parts.concat());
        }
        at = start;
    }
}

fn number_of(document: &lopdf::Document, object: &lopdf::Object) -> Option<f64> {
    match document.dereference(object).ok()?.1 {
        lopdf::Object::Integer(value) => Some(*value as f64),
        // `lopdf` has only `f32`; the shortest text for such a value is the original
        // number, if that has at most seven digits.
        lopdf::Object::Real(value) => value.to_string().parse().ok(),
        _ => None,
    }
}

/// An entry of a page dictionary, inherited from the page tree if necessary.
fn page_entry<'a>(
    document: &'a lopdf::Document,
    page: lopdf::ObjectId,
    key: &[u8],
) -> Option<&'a lopdf::Object> {
    let mut dictionary = document.get_dictionary(page).ok()?;
    for _ in 0..64 {
        if let Ok(value) = dictionary.get(key) {
            return document.dereference(value).ok().map(|(_, value)| value);
        }
        let parent = dictionary.get(b"Parent").ok()?.as_reference().ok()?;
        dictionary = document.get_dictionary(parent).ok()?;
    }
    None
}

/// The version in `%PDF-1.5`.
fn pdf_version(data: &[u8]) -> (i32, i32) {
    let start = &data[..data.len().min(1024)];
    let digits = start
        .windows(5)
        .position(|text| text == b"%PDF-")
        .and_then(|at| std::str::from_utf8(start.get(at + 5..at + 8)?).ok())
        .and_then(|text| text.split_once('.'));
    digits
        .and_then(|(major, minor)| Some((major.parse().ok()?, minor.parse().ok()?)))
        .unwrap_or((1, 4))
}

fn page_rectangle(
    document: &lopdf::Document,
    page: lopdf::ObjectId,
    key: &[u8],
) -> Option<[f64; 4]> {
    let array = page_entry(document, page, key)?.as_array().ok()?;
    let mut values = [0.0; 4];
    for (slot, object) in values.iter_mut().zip(array.get(..4)?) {
        *slot = number_of(document, object)?;
    }
    let [a, b, c, d] = values;
    Some([a.min(c), b.min(d), a.max(c), b.max(d)])
}

/// Finds a rectangle in the text of the file, where its numbers have all digits.
fn with_all_digits(rectangle: [f64; 4], data: &[u8], key: &[u8]) -> Option<[f64; 4]> {
    let short = |values: [f64; 4]| values.map(|value| value as f32);
    let mut at = 0;
    while let Some(found) = data[at..].windows(key.len()).position(|text| text == key) {
        at += found + key.len();
        let rest = &data[at..data.len().min(at + 200)];
        let numbers = rest
            .split(|&byte| byte == b']')
            .next()
            .and_then(|text| std::str::from_utf8(text).ok())
            .map(|text| text.trim_start().trim_start_matches('['));
        let mut values = [0.0_f64; 4];
        let mut words = numbers.unwrap_or_default().split_ascii_whitespace();
        if values.iter_mut().all(|slot| {
            words
                .next()
                .and_then(|word| word.parse().ok())
                .map(|value| *slot = value)
                .is_some()
        }) {
            let [a, b, c, d] = values;
            let exact = [a.min(c), b.min(d), a.max(c), b.max(d)];
            if short(exact) == short(rectangle) {
                return Some(exact);
            }
        }
    }
    None
}

/// The same for a file whose objects may be in compressed streams.
fn exact_rectangle(
    rectangle: [f64; 4],
    document: &lopdf::Document,
    data: &[u8],
    key: &[u8],
) -> [f64; 4] {
    let digits = |value: &f64| value.to_string().bytes().filter(u8::is_ascii_digit).count();
    if rectangle.iter().all(|value| digits(value) < 7) {
        return rectangle;
    }
    let in_stream = |object: &lopdf::Object| {
        let stream = object.as_stream().ok()?;
        if !stream.dict.has_type(b"ObjStm") {
            return None;
        }
        with_all_digits(rectangle, &stream.decompressed_content().ok()?, key)
    };
    with_all_digits(rectangle, data, key)
        .or_else(|| document.objects.values().find_map(in_stream))
        .unwrap_or(rectangle)
}

impl ImageInfo {
    /// Reads the header of an image. `page` counts from 1.
    pub fn read(
        path: Arc<str>,
        data: Arc<[u8]>,
        page: i32,
        page_box: PageBox,
    ) -> Result<Self, String> {
        let mut info = Self {
            path,
            kind: ImageKind::Png,
            data: data.clone(),
            width: 0.0,
            height: 0.0,
            x_res: 0,
            y_res: 0,
            color_depth: 0,
            pages: 1,
            page,
            bbox: [0.0; 4],
            rotate: 0,
            version: (0, 0),
            group: None,
            copied: false,
            document: None,
        };
        if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            info.read_png().ok_or("reading PNG image failed")?;
        } else if data.starts_with(&[0xFF, 0xD8]) {
            info.kind = ImageKind::Jpeg;
            let header = jpeg_header(&data).ok_or("reading JPEG image failed")?;
            info.width = f64::from(header.width);
            info.height = f64::from(header.height);
            info.x_res = header.x_res;
            info.y_res = header.y_res;
            info.color_depth = i32::from(header.bits);
        } else if data.windows(5).take(1024).any(|window| window == b"%PDF-") {
            info.kind = ImageKind::Pdf;
            info.read_pdf(page_box)?;
        } else {
            return Err("unknown type of image".into());
        }
        if info.width <= 0.0 || info.height <= 0.0 {
            return Err("invalid image dimensions".into());
        }
        Ok(info)
    }

    fn read_png(&mut self) -> Option<()> {
        let data = self.data.clone();
        for (kind, body) in png_chunks(&data) {
            match kind {
                b"IHDR" => {
                    self.width = f64::from(be32(body, 0)?);
                    self.height = f64::from(be32(body, 4)?);
                    self.color_depth = i32::from(*body.get(8)?);
                }
                b"pHYs" if body.get(8) == Some(&1) => {
                    let inch = |value: u32| (f64::from(value) * 0.0254).round() as i32;
                    self.x_res = inch(be32(body, 0)?);
                    self.y_res = inch(be32(body, 4)?);
                }
                b"IDAT" => break,
                _ => {}
            }
        }
        let header = data.get(16..29)?;
        let (bits, color, interlace) = (header[8], header[9], header[12]);
        self.group = matches!(color, 4 | 6).then_some(GroupKind::Bitmap);
        self.copied = matches!(color, 0 | 2)
            && interlace == 0
            && bits <= 16
            && !png_chunks(&data)
                .take_while(|(kind, _)| *kind != b"IDAT")
                .any(|(kind, body)| match kind {
                    b"gAMA" => be32(body, 0) != Some(100_000),
                    b"tRNS" | b"sBIT" | b"cHRM" | b"sRGB" | b"bKGD" | b"sPLT" => true,
                    _ => false,
                });
        (self.width > 0.0).then_some(())
    }

    fn read_pdf(&mut self, page_box: PageBox) -> Result<(), String> {
        let document = load_document(&self.data)
            .map_err(|error| format!("reading PDF image failed: {error}"))?;
        let pages = document.get_pages();
        self.pages = pages.len() as i32;
        let id = *u32::try_from(self.page)
            .ok()
            .and_then(|page| pages.get(&page))
            .ok_or("required page does not exist")?;
        let rectangle = |key: &[u8]| {
            page_rectangle(&document, id, key)
                .map(|found| exact_rectangle(found, &document, &self.data, key))
        };
        let media = rectangle(b"MediaBox").unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let crop = rectangle(b"CropBox").unwrap_or(media);
        let chosen = match page_box {
            PageBox::Media => media,
            PageBox::Crop => crop,
            _ => rectangle(page_box.key()).unwrap_or(crop),
        };
        // A box cannot reach beyond the medium.
        let clipped = [
            chosen[0].max(media[0]),
            chosen[1].max(media[1]),
            chosen[2].min(media[2]),
            chosen[3].min(media[3]),
        ];
        self.bbox = if clipped[0] < clipped[2] && clipped[1] < clipped[3] {
            clipped
        } else {
            media
        };
        self.rotate = page_entry(&document, id, b"Rotate")
            .and_then(|value| number_of(&document, value))
            .map_or(0, |angle| (angle as i32).rem_euclid(360));
        // pdfTeX keeps the size, but not the box, in single precision.
        self.width = f64::from((self.bbox[2] - self.bbox[0]) as f32);
        self.height = f64::from((self.bbox[3] - self.bbox[1]) as f32);
        if self.rotate % 180 == 90 {
            std::mem::swap(&mut self.width, &mut self.height);
        }
        self.version = pdf_version(&self.data);
        self.group = page_entry(&document, id, b"Group")
            .is_some_and(|group| group.as_dict().is_ok())
            .then_some(GroupKind::Page);
        self.document = Some(Arc::new(document));
        Ok(())
    }

    /// Entries of the resources of an included page that are no dictionaries, with
    /// the names of their types.
    /// The procedure sets that the samples need, as in `/ProcSet`.
    pub fn color_procedures(&self) -> &'static [&'static str] {
        let gray = match self.kind {
            ImageKind::Png => match self.data.get(25) {
                Some(3) => return &["/ImageC", "/ImageI"],
                color => matches!(color, Some(0 | 4)),
            },
            ImageKind::Jpeg => jpeg_header(&self.data).is_some_and(|header| header.components == 1),
            ImageKind::Pdf => return &[],
        };
        if gray { &["/ImageB"] } else { &["/ImageC"] }
    }

    /// A font dictionary in an included page can trigger the first map read.
    pub(crate) fn has_page_fonts(&self) -> bool {
        let Some(document) = &self.document else {
            return false;
        };
        let Some(&id) = document.get_pages().get(&(self.page as u32)) else {
            return false;
        };
        page_entry(document, id, b"Resources")
            .and_then(|resources| resources.as_dict().ok()?.get(b"Font").ok())
            .and_then(|fonts| document.dereference(fonts).ok()?.1.as_dict().ok())
            .is_some_and(|fonts| !fonts.is_empty())
    }

    pub fn odd_resources(&self) -> Vec<(String, &'static str)> {
        let entries = self.document.as_ref().and_then(|document| {
            let id = *document.get_pages().get(&(self.page as u32))?;
            let resources = page_entry(document, id, b"Resources")?.as_dict().ok()?;
            let odd = |(key, value): (&Vec<u8>, &lopdf::Object)| {
                let kind = match document.dereference(value).map(|(_, value)| value) {
                    Ok(lopdf::Object::Dictionary(_)) => return None,
                    Ok(lopdf::Object::Boolean(_)) => "boolean",
                    Ok(lopdf::Object::Integer(_)) => "integer",
                    Ok(lopdf::Object::Real(_)) => "real",
                    Ok(lopdf::Object::String(..)) => "string",
                    Ok(lopdf::Object::Name(_)) => "name",
                    Ok(lopdf::Object::Array(_)) => "array",
                    Ok(lopdf::Object::Stream(_)) => "stream",
                    _ => "null",
                };
                (key != b"ProcSet" && key != b"Font")
                    .then(|| (String::from_utf8_lossy(key).into_owned(), kind))
            };
            Some(resources.iter().filter_map(odd).collect())
        });
        entries.unwrap_or_default()
    }

    /// Writes the group of `group` as an object.
    pub fn write_group(&self, writer: &mut PdfWriter, copies: &mut CopiedFiles) -> Option<usize> {
        let mut body = b"<< /Type /Group /S /Transparency /I true /CS /DeviceRGB >>".to_vec();
        if self.group? == GroupKind::Page {
            let document = self.document.as_ref()?;
            let id = *document.get_pages().get(&(self.page as u32))?;
            let group = page_entry(document, id, b"Group")?;
            let copied = copies.of(&self.data);
            body.clear();
            copied.write_value(document, group, writer, &mut body, 0);
        }
        Some(writer.add(body))
    }

    /// The matrix that maps the unit square (bitmaps) or the page box (PDF) to a
    /// rectangle with the given corner and size.
    pub fn placement(&self, x: f64, y: f64, width: f64, height: f64) -> [f64; 6] {
        if self.kind != ImageKind::Pdf {
            return [width, 0.0, 0.0, height, x, y];
        }
        let (sx, sy) = (width / self.width, height / self.height);
        let [left, bottom, right, top] = self.bbox;
        // First the rotation around the box, then scaling and shifting.
        match self.rotate {
            90 => [0.0, -sy, sx, 0.0, x - bottom * sx, y + right * sy],
            180 => [-sx, 0.0, 0.0, -sy, x + right * sx, y + top * sy],
            270 => [0.0, sy, -sx, 0.0, x + top * sx, y - left * sy],
            _ => [sx, 0.0, 0.0, sy, x - left * sx, y - bottom * sy],
        }
    }

    /// Writes the image as object `target`. `attr` and `color_space` come from
    /// `\pdfximage`, `gamma` is that of the output and of bitmaps that do not say it.
    pub fn embed(
        &self,
        writer: &mut PdfWriter,
        target: usize,
        attr: &str,
        color_space: Option<i32>,
        gamma: Option<(i32, i32)>,
        copies: &mut CopiedFiles,
    ) -> Result<(), String> {
        match self.kind {
            ImageKind::Jpeg => self.embed_jpeg(writer, target, attr, color_space),
            ImageKind::Png => self.embed_png(writer, target, attr, gamma),
            ImageKind::Pdf => self.embed_pdf(writer, target, attr, copies),
        }
    }

    fn header(&self, attr: &str) -> String {
        format!(
            "/Type /XObject\n/Subtype /Image\n{attr}\n/Width {}\n/Height {}",
            self.width as i64, self.height as i64
        )
    }

    fn embed_jpeg(
        &self,
        writer: &mut PdfWriter,
        target: usize,
        attr: &str,
        color_space: Option<i32>,
    ) -> Result<(), String> {
        let header = jpeg_header(&self.data).ok_or("reading JPEG image failed")?;
        let mut dictionary = self.header(attr);
        let _ = write!(dictionary, "\n/BitsPerComponent {}", header.bits);
        let space = match (color_space, header.components) {
            (Some(object), _) => format!("{object} 0 R"),
            (None, 1) => "/DeviceGray".into(),
            (None, 3) => "/DeviceRGB".into(),
            (None, 4) => "/DeviceCMYK".into(),
            _ => return Err("unsupported number of color components in JPEG image".into()),
        };
        let _ = write!(dictionary, "\n/ColorSpace {space}");
        if header.components == 4 && header.adobe {
            dictionary.push_str("\n/Decode [1 0 1 0 1 0 1 0]");
        }
        dictionary.push_str("\n/Filter /DCTDecode");
        writer.set_stream(target, dictionary, self.data.clone());
        Ok(())
    }

    fn embed_png(
        &self,
        writer: &mut PdfWriter,
        target: usize,
        attr: &str,
        gamma: Option<(i32, i32)>,
    ) -> Result<(), String> {
        let (mut idat, mut palette) = (Vec::new(), None);
        let (mut bits, mut color, mut interlaced, mut transparent) = (8, 2, false, false);
        let mut file_gamma = None;
        for (kind, body) in png_chunks(&self.data) {
            match kind {
                b"IHDR" if body.len() >= 13 => {
                    (bits, color, interlaced) = (body[8], body[9], body[12] != 0);
                }
                b"PLTE" => palette = Some(body),
                b"tRNS" => transparent = true,
                b"gAMA" if idat.is_empty() => {
                    file_gamma = file_gamma.or(be32(body, 0).map(|value| f64::from(value) / 1e5));
                }
                b"sRGB" if idat.is_empty() => file_gamma = Some(1.0 / 2.2),
                b"IDAT" => idat.extend_from_slice(body),
                _ => {}
            }
        }
        let exponent = gamma.and_then(|(device, image)| {
            let file = file_gamma.unwrap_or(1000.0 / f64::from(image));
            let product = file * f64::from(device) / 1000.0;
            // Small corrections are not worth the loss.
            ((product - 1.0).abs() > 0.05 && product > 0.0).then_some(1.0 / product)
        });
        let correct = |value: u8| match exponent {
            Some(exponent) => correct_gamma(value, exponent),
            None => value,
        };
        let mut dictionary = self.header(attr);
        let deep = bits > 8 && writer.version >= (1, 5);
        let usable = match color {
            0 | 2 => (exponent.is_none() || bits == 1) && (bits <= 8 || deep),
            _ => color == 3,
        };
        if !interlaced && !transparent && usable {
            // The data can be used as it is: PDF knows the same prediction.
            let colors = if color == 2 { 3 } else { 1 };
            let space = match (color, palette) {
                (0, _) => "/DeviceGray".into(),
                (3, Some(palette)) => {
                    let last = (palette.len() / 3).max(1) - 1;
                    let palette: Vec<u8> = palette.iter().map(|&value| correct(value)).collect();
                    let palette = writer.add_stream("", palette);
                    format!("[/Indexed /DeviceRGB {last} {palette} 0 R]")
                }
                _ => "/DeviceRGB".to_owned(),
            };
            let _ = write!(
                dictionary,
                "\n/BitsPerComponent {bits}\n/ColorSpace {space}\n/Filter /FlateDecode\n\
                 /DecodeParms << /Colors {colors} /Columns {} /BitsPerComponent {bits} \
                 /Predictor 10 >>",
                self.width as i64
            );
            writer.set_stream(target, dictionary, idat);
            return Ok(());
        }
        let conversion = Conversion {
            level: writer.compress_level.max(1),
            deep,
            exponent: exponent.map(f64::to_bits),
        };
        let picture = writer.cache.picture(&self.data, conversion)?;
        let bits = if deep { 16 } else { 8 };
        if let Some(alpha) = &picture.alpha {
            let mask = writer.add_stream(
                format!(
                    "{}\n/BitsPerComponent 8\n/ColorSpace /DeviceGray\n/Filter /FlateDecode",
                    self.header("")
                ),
                alpha.clone(),
            );
            let _ = write!(dictionary, "\n/SMask {mask} 0 R");
        }
        let space = if picture.gray {
            "/DeviceGray"
        } else {
            "/DeviceRGB"
        };
        let _ = write!(
            dictionary,
            "\n/BitsPerComponent {bits}\n/ColorSpace {space}\n/Filter /FlateDecode"
        );
        writer.set_stream(target, dictionary, picture.samples.clone());
        Ok(())
    }

    fn embed_pdf(
        &self,
        writer: &mut PdfWriter,
        target: usize,
        attr: &str,
        copies: &mut CopiedFiles,
    ) -> Result<(), String> {
        let document = self.document.as_ref().ok_or("no PDF document")?;
        let id = *document
            .get_pages()
            .get(&(self.page as u32))
            .ok_or("no such page")?;
        // Pages of one file share fonts and images.
        let copied = copies.of(&self.data);
        let mut dictionary = format!(
            "/Type /XObject\n/Subtype /Form\n/FormType 1\n{attr}\n/BBox [{}]",
            self.bbox.map(|value| number(value, 4)).join(" ")
        )
        .into_bytes();
        if writer.hidden_info & 2 == 0 {
            let path = super::output::string(self.path.as_bytes());
            dictionary.extend_from_slice(b"\n/PTEX.FileName ");
            dictionary.extend(path.chars().map(|ch| ch as u8));
        }
        if writer.hidden_info & 4 == 0 {
            dictionary.extend_from_slice(format!("\n/PTEX.PageNumber {}", self.page).as_bytes());
        }
        if writer.hidden_info & 8 == 0
            && let Ok(info @ lopdf::Object::Reference(_)) = document.trailer.get(b"Info")
        {
            dictionary.extend_from_slice(b"\n/PTEX.InfoDict ");
            copied.write_value(document, info, writer, &mut dictionary, 0);
        }
        if let Some(resources) = page_entry(document, id, b"Resources") {
            dictionary.extend_from_slice(b"\n/Resources ");
            copied.write_value(document, resources, writer, &mut dictionary, 0);
        }
        if let Some(group) = page_entry(document, id, b"Group") {
            dictionary.extend_from_slice(b"\n/Group ");
            copied.write_value(document, group, writer, &mut dictionary, 0);
        }
        let mut contents = document.get_page_content(id);
        contents.push(b'\n');
        writer.set_stream(target, dictionary, contents);
        Ok(())
    }
}

fn correct_gamma(value: u8, exponent: f64) -> u8 {
    (255.0 * (f64::from(value) / 255.0).powf(exponent)).round() as u8
}

/// What happens to the samples of a bitmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Conversion {
    /// Level of compression.
    pub level: u32,
    /// Keep 16 bits.
    pub deep: bool,
    /// Bits of the exponent for gamma correction.
    pub exponent: Option<u64>,
}

/// A bitmap that the PDF file cannot take as it is, in compressed form.
#[derive(Debug)]
pub struct Picture {
    pub gray: bool,
    pub samples: Arc<[u8]>,
    /// `None` when every pixel is opaque.
    pub alpha: Option<Arc<[u8]>>,
}

impl Picture {
    pub fn from_png(data: &[u8], conversion: Conversion) -> Result<Self, String> {
        let picture = image::load_from_memory_with_format(data, image::ImageFormat::Png)
            .map_err(|error| format!("reading PNG image failed: {error}"))?;
        let gray = !picture.color().has_color();
        let colors = if gray { 1 } else { 3 };
        let (mut samples, mut alpha) = (Vec::new(), Vec::new());
        let exponent = conversion.exponent.map(f64::from_bits);
        if conversion.deep {
            for pixel in picture.to_rgba16().pixels() {
                let color = pixel.0[..colors].iter().map(|&value| match exponent {
                    Some(exponent) => {
                        (65535.0 * (f64::from(value) / 65535.0).powf(exponent)).round() as u16
                    }
                    None => value,
                });
                samples.extend(color.flat_map(u16::to_be_bytes));
                alpha.push((pixel.0[3] >> 8) as u8);
            }
        } else {
            let mut add = |pixel: [u8; 4]| {
                let color = pixel[..colors].iter().map(|&value| match exponent {
                    Some(exponent) => correct_gamma(value, exponent),
                    None => value,
                });
                samples.extend(color);
                alpha.push(pixel[3]);
            };
            if picture.color().bytes_per_pixel() / picture.color().channel_count() == 2 {
                // Like libpng, take the high byte.
                for pixel in picture.to_rgba16().pixels() {
                    add(pixel.0.map(|value| (value >> 8) as u8));
                }
            } else {
                picture.to_rgba8().pixels().for_each(|pixel| add(pixel.0));
            }
        }
        let opaque = alpha.iter().all(|&value| value == 255);
        Ok(Self {
            gray,
            samples: compress(&samples, conversion.level).into(),
            alpha: (!opaque).then(|| compress(&alpha, conversion.level).into()),
        })
    }
}

/// What is already in the output, for each included file.
#[derive(Debug, Default)]
pub struct CopiedFiles(Vec<(Arc<[u8]>, CopiedObjects)>);

impl CopiedFiles {
    /// Each image reads its file anew, so the same data can be in two places.
    fn of(&mut self, data: &Arc<[u8]>) -> &mut CopiedObjects {
        let known = self.0.iter().position(|(known, _)| known == data);
        let at = known.unwrap_or_else(|| {
            self.0.push((data.clone(), CopiedObjects::default()));
            self.0.len() - 1
        });
        &mut self.0[at].1
    }
}

/// Objects of an included file that are already in the output.
#[derive(Debug, Default)]
pub struct CopiedObjects {
    numbers: HashMap<lopdf::ObjectId, usize>,
}

impl CopiedObjects {
    /// Copies the referenced object once and gives its new number.
    fn copy(
        &mut self,
        document: &lopdf::Document,
        id: lopdf::ObjectId,
        writer: &mut PdfWriter,
        depth: usize,
    ) -> Option<usize> {
        if let Some(&number) = self.numbers.get(&id) {
            return Some(number);
        }
        let object = document.get_object(id).ok()?;
        let number = writer.reserve();
        self.numbers.insert(id, number);
        if let lopdf::Object::Stream(stream) = object {
            let mut inside = Vec::new();
            for (key, value) in stream.dict.iter().filter(|(key, _)| *key != b"Length") {
                write_name(key, &mut inside);
                inside.push(b' ');
                self.write_value(document, value, writer, &mut inside, depth + 1);
                inside.push(b'\n');
            }
            writer.set_stream(number, inside, stream.content.clone());
        } else {
            let mut body = Vec::new();
            self.write_value(document, object, writer, &mut body, depth + 1);
            writer.set(number, body);
        }
        Some(number)
    }

    fn write_value(
        &mut self,
        document: &lopdf::Document,
        value: &lopdf::Object,
        writer: &mut PdfWriter,
        out: &mut Vec<u8>,
        depth: usize,
    ) {
        use lopdf::Object;
        if depth > 200 {
            out.extend_from_slice(b"null");
            return;
        }
        match value {
            Object::Null => out.extend_from_slice(b"null"),
            Object::Boolean(value) => out.extend_from_slice(value.to_string().as_bytes()),
            Object::Integer(value) => out.extend_from_slice(value.to_string().as_bytes()),
            Object::Real(value) => {
                out.extend_from_slice(number(f64::from(*value), 6).as_bytes());
            }
            Object::Name(name) => write_name(name, out),
            Object::String(bytes, _) => {
                out.push(b'<');
                for byte in bytes {
                    out.extend_from_slice(format!("{byte:02X}").as_bytes());
                }
                out.push(b'>');
            }
            Object::Array(items) => {
                out.push(b'[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(b' ');
                    }
                    self.write_value(document, item, writer, out, depth + 1);
                }
                out.push(b']');
            }
            Object::Dictionary(dictionary) => {
                out.extend_from_slice(b"<<");
                for (key, item) in dictionary.iter() {
                    // Links back to the page tree would copy the whole file.
                    if key == b"Parent" || key == b"StructParents" || key == b"StructParent" {
                        continue;
                    }
                    write_name(key, out);
                    out.push(b' ');
                    self.write_value(document, item, writer, out, depth + 1);
                }
                out.extend_from_slice(b">>");
            }
            Object::Stream(_) => out.extend_from_slice(b"null"),
            Object::Reference(id) => match self.copy(document, *id, writer, depth) {
                Some(number) => out.extend_from_slice(format!("{number} 0 R").as_bytes()),
                None => out.extend_from_slice(b"null"),
            },
        }
    }
}

fn write_name(name: &[u8], out: &mut Vec<u8>) {
    out.push(b'/');
    for &byte in name {
        if byte.is_ascii_graphic() && !b"()<>[]{}/%#".contains(&byte) {
            out.push(byte);
        } else {
            out.extend_from_slice(format!("#{byte:02X}").as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::cache::PdfCache;

    #[test]
    fn page_boxes_keep_all_digits() {
        let data = b"/MediaBox[0 0 1 2] /MediaBox [ 0.0 0 1234.56789 20.1234567 ]";
        let read = [0.0, 0.0, f64::from(1234.5679_f32), f64::from(20.123457_f32)];
        assert_eq!(
            with_all_digits(read, data, b"MediaBox"),
            Some([0.0, 0.0, 1234.56789, 20.1234567])
        );
        assert_eq!(with_all_digits(read, b"/MediaBox [", b"MediaBox"), None);
    }

    fn png(color: image::DynamicImage) -> Arc<[u8]> {
        let mut out = std::io::Cursor::new(Vec::new());
        color.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner().into()
    }

    fn embedded(info: &ImageInfo) -> lopdf::Document {
        let mut writer = PdfWriter::new(5, false, (1, 5), PdfCache::default());
        let target = writer.reserve();
        info.embed(
            &mut writer,
            target,
            "/Extra true",
            None,
            None,
            &mut CopiedFiles::default(),
        )
        .unwrap();
        let pages = writer.add("<< /Type /Pages /Kids [] /Count 0 >>");
        let catalog = writer.add(format!("<< /Type /Catalog /Pages {pages} 0 R >>"));
        lopdf::Document::load_mem(&writer.finish(&format!("/Root {catalog} 0 R"))).unwrap()
    }

    #[test]
    fn the_first_segment_of_a_jpeg_file_gives_its_resolution() {
        let segment = |kind: u8, body: &[u8]| {
            let length = (body.len() as u16 + 2).to_be_bytes();
            [&[0xFF, kind], &length[..], body].concat()
        };
        let jfif = |unit: u8, x: u8, y: u8| {
            let body = [b"JFIF\0\x01\x01", &[unit, 0, x, 0, y, 0, 0][..]].concat();
            segment(0xE0, &body)
        };
        // The unit and both resolutions, 1/2 behind them: `size` / 2.
        let exif = |unit: u8, size: u8| {
            let mut body = b"Exif\0\0MM\0*\0\0\0\x08\0\x03".to_vec();
            for tag in [0x1A, 0x1B] {
                body.extend_from_slice(&[1, tag, 0, 5, 0, 0, 0, 1, 0, 0, 0, 50]);
            }
            body.extend_from_slice(&[1, 0x28, 0, 3, 0, 0, 0, 1, 0, unit, 0, 0]);
            body.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, size, 0, 0, 0, 2]);
            segment(0xE1, &body)
        };
        let resolution = |segments: &[Vec<u8>]| {
            let data = [&[0xFF, 0xD8][..], &segments.concat()].concat();
            jpeg_resolution(&data)
        };
        assert_eq!(resolution(&[jfif(1, 100, 120)]), (100, 120));
        assert_eq!(resolution(&[jfif(1, 100, 0)]), (100, 100));
        assert_eq!(resolution(&[jfif(2, 37, 38)]), (93, 96));
        assert_eq!(resolution(&[jfif(0, 1, 1)]), (0, 0));
        assert_eq!(resolution(&[exif(2, 201)]), (100, 100));
        assert_eq!(resolution(&[exif(3, 80)]), (101, 101));
        assert_eq!(resolution(&[exif(2, 200), jfif(1, 10, 10)]), (100, 100));
        assert_eq!(resolution(&[jfif(0, 1, 1), exif(2, 200)]), (0, 0));
        assert_eq!(
            resolution(&[segment(0xEE, b"Adobe"), jfif(1, 10, 10)]),
            (0, 0)
        );
        assert_eq!(resolution(&[segment(0xE1, b"Exif\0\0II*\0")]), (72, 72));
    }

    #[test]
    fn some_chunks_of_png_files_prevent_a_copy() {
        let plain = png(image::DynamicImage::new_rgb8(2, 2));
        // The header ends after 8 + 25 bytes.
        let copied = |kind: &[u8; 4], body: &[u8]| {
            let length = (body.len() as u32).to_be_bytes();
            let chunk = [&length[..], kind, body, &[0; 4]].concat();
            let data = [&plain[..33], &chunk, &plain[33..]].concat();
            let info = ImageInfo::read("a.png".into(), data.into(), 1, PageBox::Crop);
            info.unwrap().copied
        };
        assert!(copied(b"tEXt", b"a\0b"));
        assert!(copied(b"gAMA", &100_000u32.to_be_bytes()));
        assert!(!copied(b"gAMA", &45_455u32.to_be_bytes()));
        assert!(!copied(b"sBIT", &[8, 8, 8]));
        assert!(!copied(b"sRGB", &[0]));
    }

    #[test]
    fn damaged_files_are_written_again() {
        let file = |length: &str, table: &str| {
            format!(
                "%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
                 2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
                 3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R >>\n\
                 endobj\n4 0 obj\n<< /Length1 7 /Length {length}/X 1 >>\nstream\n\
                 0 0 5 obj 5 re f\nendstream\nendobj\n5 0 obj\n3\nendobj\n{table}\
                 trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n0\n%%EOF"
            )
        };
        let table = "xref\n0 1\n0000000000 65535 f\n";
        for length in ["5 0 R", "17", "300"] {
            let document = load_document(file(length, table).as_bytes()).unwrap();
            let page = document.get_pages()[&1];
            let contents = document.get_page_content(page);
            assert_eq!(contents.trim_ascii(), b"0 0 5 obj 5 re f", "{length}");
        }
        assert!(load_document(b"%PDF-1.4 1 0 obj 2 endobj").is_err());
    }

    #[test]
    fn png_with_and_without_transparency() {
        let mut picture = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
        let opaque = image::DynamicImage::ImageRgba8(picture.clone()).to_rgb8();
        let info = ImageInfo::read("a.png".into(), png(opaque.into()), 1, PageBox::Crop).unwrap();
        assert_eq!((info.width, info.height, info.color_depth), (3.0, 2.0, 8));
        let document = embedded(&info);
        let stream = document.get_object((1, 0)).unwrap().as_stream().unwrap();
        assert!(stream.dict.get(b"Extra").is_ok() && stream.dict.get(b"SMask").is_err());

        picture.put_pixel(1, 1, image::Rgba([1, 2, 3, 128]));
        let info = ImageInfo::read("a.png".into(), png(picture.into()), 1, PageBox::Crop).unwrap();
        let document = embedded(&info);
        let stream = document.get_object((1, 0)).unwrap().as_stream().unwrap();
        let mask = stream.dict.get(b"SMask").unwrap().as_reference().unwrap();
        let mask = document.get_object(mask).unwrap().as_stream().unwrap();
        assert_eq!(
            mask.decompressed_content().unwrap(),
            [255, 255, 255, 255, 128, 255]
        );
    }

    #[test]
    fn samples_of_16_bits_and_gamma_correction() {
        let conversion = Conversion {
            level: 5,
            deep: false,
            exponent: None,
        };
        let deep: Vec<u16> = vec![0x0182, 0x12ff, 0xffff];
        let deep = image::ImageBuffer::<image::Luma<u16>, _>::from_raw(3, 1, deep).unwrap();
        let deep = png(deep.into());
        let samples = |data: &[u8], conversion| {
            let picture = Picture::from_png(data, conversion).unwrap();
            let mut samples = Vec::new();
            let mut reader = flate2::read::ZlibDecoder::new(&picture.samples[..]);
            std::io::Read::read_to_end(&mut reader, &mut samples).unwrap();
            samples
        };
        assert_eq!(samples(&deep, conversion), [0x01, 0x12, 0xff]);
        let kept = Conversion {
            deep: true,
            ..conversion
        };
        assert_eq!(samples(&deep, kept), [1, 0x82, 0x12, 0xff, 0xff, 0xff]);

        // The values of pdfTeX for `\pdfgamma=2200` and a linear file.
        let shades = image::GrayImage::from_raw(6, 1, vec![0, 21, 42, 126, 210, 252]).unwrap();
        let corrected = Conversion {
            exponent: Some((1.0_f64 / 2.2).to_bits()),
            ..conversion
        };
        assert_eq!(
            samples(&png(shades.into()), corrected),
            [0, 82, 112, 185, 233, 254]
        );
    }

    #[test]
    fn a_pdf_page_becomes_a_form_with_its_resources() {
        let mut writer = PdfWriter::new(9, true, (1, 5), PdfCache::default());
        let shared = writer.add("<< /ExtGState << /G << /ca 0.5 >> >> >>");
        let content = writer.add_stream("", b"/G gs 0 0 1 1 re f".to_vec());
        let pages = writer.reserve();
        let page = writer.add(format!(
            "<< /Type /Page /Parent {pages} 0 R /Contents {content} 0 R /Rotate 90 >>"
        ));
        writer.set(
            pages,
            format!(
                "<< /Type /Pages /Kids [{page} 0 R] /Count 1 /MediaBox [0 0 200 100] \
                 /CropBox [10 20 110 70] /Resources {shared} 0 R >>"
            ),
        );
        let catalog = writer.add(format!("<< /Type /Catalog /Pages {pages} 0 R >>"));
        let data: Arc<[u8]> = writer.finish(&format!("/Root {catalog} 0 R")).into();

        let info = ImageInfo::read("a.pdf".into(), data.clone(), 1, PageBox::Crop).unwrap();
        assert_eq!((info.width, info.height, info.pages), (50.0, 100.0, 1));
        // The rotated box fills the target rectangle.
        let [a, b, c, d, e, f] = info.placement(5.0, 7.0, 100.0, 200.0);
        let map = |x: f64, y: f64| (a * x + c * y + e, b * x + d * y + f);
        assert_eq!(map(10.0, 20.0), (5.0, 207.0));
        assert_eq!(map(110.0, 70.0), (105.0, 7.0));

        let document = embedded(&info);
        let form = document.get_object((1, 0)).unwrap().as_stream().unwrap();
        let state = form.dict.get(b"Resources").unwrap().as_dict().unwrap();
        assert!(state.get(b"ExtGState").is_ok());
        assert!(ImageInfo::read("a.pdf".into(), data, 2, PageBox::Crop).is_err());
    }
}
