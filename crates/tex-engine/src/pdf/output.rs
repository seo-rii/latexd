//! Writes typeset pages as a PDF file.

#[cfg(feature = "opentype")]
mod native;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;

use super::cache::PdfCache;
use super::fontmap::FontMap;
use super::fonts::{BitmapFont, Drawn, FontProgram, FontSet, Glyph, TfmWidths};
use super::image::GroupKind;
use super::page::{Bytes, DestId, DestKind, LiteralMode, Page, PageOp, PageRect, PlacedDest};
use super::type1::subset_tag;
use super::writer::{ObjectCounts, PdfWriter, number};
use crate::host::Host;
use crate::md5::{hex, md5};
use crate::pdfstate::{Action, Object, Outline, PdfState, Spec, Target};

/// Scaled points in one PDF unit.
pub const SP_PER_BP: f64 = 65536.0 * 72.27 / 72.0;

/// A font of the engine, by its number.
#[derive(Debug, Clone, Default)]
pub struct EngineFont {
    pub tfm: String,
    pub size: i32,
    pub expand: i32,
    /// Distance of the glyphs from the left edges of their characters, which is
    /// half of the space that letterspacing adds.
    pub shift: i32,
}

/// Values of the parameters that matter at the end of the job.
#[derive(Debug, Clone, Default)]
pub struct OutputParams {
    pub compress_level: u32,
    pub object_streams: bool,
    pub separate_info: bool,
    pub version: (u8, u8),
    pub decimal_digits: usize,
    /// Pixels per inch in bitmap fonts.
    pub bitmap_resolution: i32,
    pub to_unicode: bool,
    /// `/CharSet` in font descriptors.
    pub char_sets: bool,
    /// `/ProcSet` in resources.
    pub proc_sets: bool,
    /// `\pdfsuppressptexinfo`
    pub hidden_info: i32,
    pub pages_attr: Vec<u8>,
    pub omit_info: bool,
    /// `/Trapped /False` in the document information if it has no such entry.
    pub trapped: bool,
    /// `D:YYYYMMDDhhmmssZ`
    pub creation_date: Option<String>,
    /// Write all objects that something refers to; pdfTeX wants to be told.
    pub follow_references: bool,
    /// Place pictures at the precision of the XDV driver.
    #[cfg(feature = "opentype")]
    pub xetex_pictures: bool,
}

/// Everything that goes into the file.
pub struct Document<'a> {
    pub state: &'a PdfState,
    pub fonts: &'a [EngineFont],
    pub params: OutputParams,
}

#[derive(Debug, Clone, Default)]
pub struct PdfOutput {
    #[cfg(feature = "opentype")]
    pub error: Option<String>,
    pub data: Vec<u8>,
    pub warnings: Vec<String>,
    pub(crate) counts: ObjectCounts,
    pub(crate) font_files: Vec<String>,
}

/// A font dictionary: one for each TFM name.
struct FontUse {
    name: String,
    /// Number in the resource name `/F...`.
    number: i32,
    program: Arc<FontProgram>,
    codes: BTreeSet<u8>,
    /// Printed `/Widths` entries, in thousandths of the font size.
    widths: Vec<f64>,
    metrics: Arc<TfmWidths>,
    /// Engine fonts with this name.
    engine: BTreeSet<i32>,
}

struct Output<'a> {
    document: &'a Document<'a>,
    writer: PdfWriter,
    set: FontSet<'a>,
    #[cfg(feature = "opentype")]
    native: native::Fonts,
    uses: Vec<FontUse>,
    use_index: HashMap<String, usize>,
    form_done: BTreeSet<i32>,
    queue: Vec<i32>,
    copies: super::image::CopiedFiles,
    /// The group for transparent bitmaps, once a page needs it.
    bitmap_group: Option<usize>,
    warnings: Vec<String>,
    places: Places,
}

/// Where actions can go.
#[derive(Default)]
struct Places {
    /// Object of each page, by page number - 1. `None`: not in this file.
    pages: Vec<Option<usize>>,
    /// Objects of the destinations in this file.
    dests: BTreeMap<DestId, usize>,
    /// An action can precede the first bead. The catalog needs the order of
    /// first references, including those from annotations.
    thread_ids: BTreeMap<DestId, usize>,
    threads: Vec<Article>,
    /// For a file with one page: the whole document and the pages and views of the
    /// destinations that are only there.
    whole: Option<(String, BTreeMap<DestId, (usize, String)>)>,
}

struct Article {
    object: usize,
    id: DestId,
    attr: Option<Bytes>,
    beads: Vec<Bead>,
}

struct Bead {
    object: usize,
    page: usize,
    rect: usize,
}

/// Resources of one content stream.
#[derive(Default)]
struct Used {
    #[cfg(feature = "opentype")]
    native: BTreeSet<usize>,
    fonts: BTreeSet<usize>,
    objects: BTreeSet<i32>,
}

/// Children of a node in the trees of pages and names.
const TREE_WIDTH: usize = 6;

pub fn write_pdf<'a>(
    document: &'a Document<'a>,
    map: FontMap,
    cache: PdfCache,
    host: Option<&'a mut (dyn Host + Send + 'static)>,
) -> PdfOutput {
    let params = &document.params;
    let mut writer = PdfWriter::new(
        params.compress_level,
        params.object_streams,
        params.version,
        cache.clone(),
    );
    writer.hidden_info = params.hidden_info;
    writer.reserve_through(document.state.objects.len());
    let mut set = FontSet::new(host, map, cache.clone());
    set.bitmap_resolution = params.bitmap_resolution;
    let output = Output {
        document,
        writer,
        set,
        #[cfg(feature = "opentype")]
        native: native::Fonts::default(),
        uses: Vec::new(),
        use_index: HashMap::new(),
        form_done: BTreeSet::new(),
        queue: Vec::new(),
        copies: Default::default(),
        bitmap_group: None,
        warnings: Vec::new(),
        places: Places::default(),
    };
    output.run()
}

/// Writes PDF files with one page each, for the pages with the given indices.
/// Links to other pages go to `whole_file`, which should be the complete document.
pub fn write_single_pages<'a>(
    document: &'a Document<'a>,
    indices: &[usize],
    whole_file: &str,
    map: FontMap,
    cache: PdfCache,
    host: Option<&'a mut (dyn Host + Send + 'static)>,
) -> Vec<Vec<u8>> {
    try_write_single_pages(document, indices, whole_file, map, cache, host).unwrap_or_default()
}

/// Report a failed font embedding before handing any previews to a caller.
pub fn try_write_single_pages<'a>(
    document: &'a Document<'a>,
    indices: &[usize],
    whole_file: &str,
    map: FontMap,
    cache: PdfCache,
    host: Option<&'a mut (dyn Host + Send + 'static)>,
) -> Result<Vec<Vec<u8>>, String> {
    let elsewhere = destination_views(document.state);
    let mut set = FontSet::new(host, map, cache.clone());
    set.bitmap_resolution = document.params.bitmap_resolution;
    let mut files = Vec::new();
    for &index in indices {
        let params = &document.params;
        let mut writer = PdfWriter::new(
            params.compress_level,
            params.object_streams,
            params.version,
            cache.clone(),
        );
        writer.hidden_info = params.hidden_info;
        writer.reserve_through(document.state.objects.len());
        let output = Output {
            document,
            writer,
            set,
            #[cfg(feature = "opentype")]
            native: native::Fonts::default(),
            uses: Vec::new(),
            use_index: HashMap::new(),
            form_done: BTreeSet::new(),
            queue: Vec::new(),
            copies: Default::default(),
            bitmap_group: None,
            warnings: Vec::new(),
            places: Places {
                whole: Some((whole_file.to_owned(), elsewhere.clone())),
                ..Places::default()
            },
        };
        let (file, fonts) = output.run_one(index)?;
        set = fonts;
        files.push(file);
    }
    Ok(files)
}

/// The page index and the view of each destination of the document.
pub(crate) fn destination_views(state: &PdfState) -> BTreeMap<DestId, (usize, String)> {
    let mut views = BTreeMap::new();
    for (index, page) in state.pages.iter().enumerate() {
        for dest in &page.dests {
            views
                .entry(dest.id.clone())
                .or_insert_with(|| (index, view(dest, page)));
        }
    }
    views
}

/// The view of a destination, without the page.
fn view(dest: &PlacedDest, page: &Page) -> String {
    let left = number(page.magnified_bp(dest.rect.left), 3);
    let top = number(
        page.magnified_bp(page.height.wrapping_sub(dest.rect.top)),
        3,
    );
    match dest.kind {
        DestKind::Xyz { zoom } => {
            let zoom = zoom.map_or("null".into(), |zoom| number(f64::from(zoom) / 1000.0, 3));
            format!("/XYZ {left} {top} {zoom}")
        }
        DestKind::Fit => "/Fit".into(),
        DestKind::FitB => "/FitB".into(),
        DestKind::FitH => format!("/FitH {top}"),
        DestKind::FitBh => format!("/FitBH {top}"),
        DestKind::FitV => format!("/FitV {left}"),
        DestKind::FitBv => format!("/FitBV {left}"),
        DestKind::FitR => format!("/FitR {}", rectangle(dest.rect, page)),
        // Only the whole file has the object.
        DestKind::Object(_) => "/Fit".into(),
    }
}

fn rectangle(rect: PageRect, page: &Page) -> String {
    [
        rect.left,
        page.height.wrapping_sub(rect.bottom),
        rect.right,
        page.height.wrapping_sub(rect.top),
    ]
    .map(|value| number(page.magnified_bp(value), 3))
    .join(" ")
}

fn text(bytes: &[u8]) -> String {
    // Latin-1, so that `bytes_of` gives the same bytes back.
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

/// The numbers in references such as `12 0 R`.
fn references(code: &[u8]) -> impl Iterator<Item = i32> {
    let ends = code.windows(4).enumerate();
    ends.filter(|(_, window)| window == b" 0 R")
        .filter_map(|(end, _)| {
            let digits = code[..end].iter().rev();
            let count = digits.take_while(|byte| byte.is_ascii_digit()).count();
            std::str::from_utf8(&code[end - count..end])
                .ok()?
                .parse()
                .ok()
        })
}

fn bytes_of(text: &str) -> Vec<u8> {
    text.chars()
        .map(|ch| u8::try_from(u32::from(ch)).unwrap_or(b'?'))
        .collect()
}

/// A PDF string: used as it is when it already has delimiters.
pub(super) fn string(bytes: &[u8]) -> String {
    let done = (bytes.starts_with(b"(") && bytes.ends_with(b")"))
        || (bytes.starts_with(b"<") && bytes.ends_with(b">"));
    if done {
        text(bytes)
    } else {
        format!("({})", text(bytes))
    }
}

fn object_list(objects: &[usize]) -> String {
    let objects: Vec<String> = objects
        .iter()
        .map(|object| format!("{object} 0 R"))
        .collect();
    objects.join(" ")
}

fn has_key(dictionary: &[u8], key: &str) -> bool {
    dictionary
        .windows(key.len())
        .enumerate()
        .any(|(at, window)| {
            window == key.as_bytes()
                && !dictionary
                    .get(at + key.len())
                    .is_some_and(u8::is_ascii_alphanumeric)
        })
}

pub(crate) fn bp(value: i32) -> f64 {
    f64::from(value) / SP_PER_BP
}

/// The nearest TeX dimension, within the largest ones.
pub(crate) fn sp(value: f64) -> i32 {
    (value * SP_PER_BP)
        .round()
        .clamp(-1_073_741_823.0, 1_073_741_823.0) as i32
}

/// Builds one content stream.
struct Content {
    out: String,
    digits: usize,
    height: i32,
    /// The current origin, as printed.
    origin: (f64, f64),
    saved: Vec<(f64, f64)>,
    text: Option<TextState>,
}

struct TextState {
    font: usize,
    size: f64,
    /// Start of the current line, relative to the origin.
    line: (f64, f64),
    /// Where the next glyph would go without an adjustment.
    pen: f64,
    v: i32,
    matrix: (f64, f64),
    array_open: bool,
    string_open: bool,
}

/// What `Content` must know about a font.
struct TextFont {
    index: usize,
    number: i32,
    size: f64,
    /// Horizontal scale and slant.
    matrix: (f64, f64),
}

impl Content {
    fn num(&self, value: f64) -> String {
        number(value, self.digits)
    }

    fn rounded(&self, value: f64) -> f64 {
        let unit = 10_f64.powi(self.digits as i32);
        (value * unit).round() / unit
    }

    fn close_array(&mut self) {
        if let Some(state) = &mut self.text {
            if std::mem::take(&mut state.string_open) {
                self.out.push(')');
            }
            if std::mem::take(&mut state.array_open) {
                self.out.push_str("]TJ\n");
            }
        }
    }

    fn end_text(&mut self) {
        self.close_array();
        if self.text.take().is_some() {
            self.out.push_str("ET\n");
        }
    }

    fn point(&self, h: i32, v: i32) -> (f64, f64) {
        (
            bp(h) - self.origin.0,
            bp(self.height.wrapping_sub(v)) - self.origin.1,
        )
    }

    fn set_origin(&mut self, h: i32, v: i32) {
        self.end_text();
        let (x, y) = self.point(h, v);
        let (x, y) = (self.rounded(x), self.rounded(y));
        if x != 0.0 || y != 0.0 {
            let _ = writeln!(self.out, "1 0 0 1 {} {} cm", self.num(x), self.num(y));
            self.origin.0 += x;
            self.origin.1 += y;
        }
    }

    fn glyph(&mut self, font: &TextFont, code: u8, width: f64, h: i32, v: i32) {
        let (x, y) = self.point(h, v);
        if self.text.is_none() {
            self.out.push_str("BT\n");
        }
        let scale = font.size * font.matrix.0;
        let same_font = self.text.as_ref().is_some_and(|state| {
            state.font == font.index
                && state.size == font.size
                && state.matrix == font.matrix
                && state.v == v
        });
        let shift = match &self.text {
            Some(state) if same_font => (state.pen - x) / scale * 1000.0,
            _ => f64::INFINITY,
        };
        if !same_font || shift.abs() > 20000.0 {
            self.close_array();
            let (px, py) = (self.rounded(x), self.rounded(y));
            let old = self.text.take();
            if old
                .as_ref()
                .is_none_or(|state| state.font != font.index || state.size != font.size)
            {
                let _ = writeln!(
                    self.out,
                    "/F{} {} Tf",
                    font.number,
                    number(font.size, self.digits.max(4))
                );
            }
            let plain = (1.0, 0.0);
            let from = old.as_ref().map_or(plain, |state| state.matrix);
            if from == plain && font.matrix == plain {
                let (lx, ly) = old.as_ref().map_or((0.0, 0.0), |state| state.line);
                let _ = writeln!(self.out, "{} {} Td", self.num(px - lx), self.num(py - ly));
            } else {
                let _ = writeln!(
                    self.out,
                    "{} 0 {} 1 {} {} Tm",
                    number(font.matrix.0, 5),
                    number(font.matrix.1, 5),
                    self.num(px),
                    self.num(py)
                );
            }
            self.text = Some(TextState {
                font: font.index,
                size: font.size,
                line: (px, py),
                pen: px,
                v,
                matrix: font.matrix,
                array_open: false,
                string_open: false,
            });
        }
        let Some(state) = &mut self.text else { return };
        if !state.array_open {
            self.out.push('[');
            state.array_open = true;
        }
        let adjust = ((state.pen - x) / scale * 1000.0).round();
        if adjust != 0.0 {
            if std::mem::take(&mut state.string_open) {
                self.out.push(')');
            }
            let _ = write!(self.out, "{adjust}");
            state.pen -= adjust / 1000.0 * scale;
        }
        if !state.string_open {
            self.out.push('(');
            state.string_open = true;
        }
        match code {
            b'(' | b')' | b'\\' => {
                self.out.push('\\');
                self.out.push(char::from(code));
            }
            33..=126 => self.out.push(char::from(code)),
            _ => {
                let _ = write!(self.out, "\\{code:03o}");
            }
        }
        state.pen += width / 1000.0 * scale;
    }

    fn rule(&mut self, h: i32, v: i32, width: i32, height: i32) {
        self.end_text();
        let (x, y) = self.point(h, v);
        let digits = self.digits.max(3);
        let text = |value: f64| number(value, digits);
        let (width, height) = (bp(width), bp(height));
        // Viewers draw a stroke with at least one pixel, so a thin rule cannot
        // disappear in a small picture.
        let (from, to, thickness) = if height <= 1.0 {
            let y = y + height / 2.0;
            ((x, y), (x + width, y), height)
        } else if width <= 1.0 {
            let x = x + width / 2.0;
            ((x, y), (x, y + height), width)
        } else {
            let _ = writeln!(
                self.out,
                "{} {} {} {} re f",
                text(x),
                text(y),
                text(width),
                text(height)
            );
            return;
        };
        let _ = writeln!(
            self.out,
            "q\n[]0 d 0 J {} w {} {} m {} {} l S\nQ",
            text(thickness),
            text(from.0),
            text(from.1),
            text(to.0),
            text(to.1)
        );
    }

    fn literal(&mut self, mode: LiteralMode, h: i32, v: i32, data: &[u8]) {
        match mode {
            LiteralMode::SetOrigin => self.set_origin(h, v),
            LiteralMode::Page => self.end_text(),
            LiteralMode::Direct => self.close_array(),
        }
        self.out.push_str(&text(data));
        self.out.push('\n');
    }
}

impl<'a> Output<'a> {
    fn run(mut self) -> PdfOutput {
        let state = self.document.state;
        let pages: Vec<Arc<Page>> = state.pages.iter().cloned().collect();
        let page_objects: Vec<usize> = (1..=pages.len() as i32)
            .map(|page| match state.page_objects.get(&page) {
                Some(&object) => object as usize,
                None => self.writer.reserve(),
            })
            .collect();
        let leaves = page_objects.len().div_ceil(TREE_WIDTH).max(1);
        let mut nodes: Vec<(usize, usize)> = (0..leaves)
            .map(|index| {
                let count = page_objects.len() - index * TREE_WIDTH;
                (self.tree_node(leaves), count.min(TREE_WIDTH))
            })
            .collect();

        self.places.pages = page_objects.iter().copied().map(Some).collect();
        for (page, &object) in pages.iter().zip(&page_objects) {
            self.write_dests(page, object);
        }
        for (index, (page, &object)) in pages.iter().zip(&page_objects).enumerate() {
            self.write_page(page, object, nodes[index / TREE_WIDTH].0);
        }
        let mut wanted: Vec<i32> = state.referenced.iter().copied().collect();
        wanted.extend(pages.iter().flat_map(|page| page.objects.iter().copied()));
        self.queue.extend(wanted);
        self.follow_document();
        while let Some(object) = self.queue.pop() {
            self.write_object(object);
        }
        // Pages that were referenced and never came.
        for (&page, &object) in &state.page_objects {
            if !self.writer.is_set(object as usize) && page as usize > pages.len() {
                self.warnings.push(format!(
                    "(dest): Page {page} has been referenced but does not exist"
                ));
                self.writer.set(object as usize, "null");
            }
        }
        self.write_fonts();
        #[cfg(feature = "opentype")]
        if let Err(message) = self.native.finish(&mut self.writer) {
            return PdfOutput {
                error: Some(message),
                ..PdfOutput::default()
            };
        }

        let mut kids = page_objects;
        while nodes.len() > 1 {
            let above = nodes.len().div_ceil(TREE_WIDTH);
            let parents: Vec<(usize, usize)> = nodes
                .chunks(TREE_WIDTH)
                .map(|chunk| {
                    let count = chunk.iter().map(|node| node.1).sum();
                    (self.tree_node(above), count)
                })
                .collect();
            for (index, (&(node, count), kids)) in
                nodes.iter().zip(kids.chunks(TREE_WIDTH)).enumerate()
            {
                let parent = parents[index / TREE_WIDTH].0;
                self.write_page_node(node, count, kids, &format!("/Parent {parent} 0 R"));
            }
            kids = nodes.iter().map(|node| node.0).collect();
            nodes = parents;
        }
        let (tree, count) = nodes[0];
        let attr = text(&self.document.params.pages_attr);
        self.write_page_node(tree, count, &kids, &attr);
        for tfm in &self.set.missing {
            self.warnings
                .push(format!("(font): Font {tfm} has no font program"));
        }
        let trailer = self.write_catalog(tree);
        let font_files = self.font_files();
        let (data, counts) = self.writer.finish_with_counts(&trailer);
        PdfOutput {
            #[cfg(feature = "opentype")]
            error: None,
            data,
            counts,
            font_files,
            warnings: self.warnings,
        }
    }

    /// Writes the page `index` alone and gives the fonts back.
    fn run_one(mut self, index: usize) -> Result<(Vec<u8>, FontSet<'a>), String> {
        let state = self.document.state;
        let Some(page) = state.pages.get(index).cloned() else {
            return Ok((Vec::new(), self.set));
        };
        let number = index as i32 + 1;
        let object = match state.page_objects.get(&number) {
            Some(&object) => object as usize,
            None => self.writer.reserve(),
        };
        let tree = self.file_part("pages");
        self.places.pages = vec![None; index];
        self.places.pages.push(Some(object));
        self.write_dests(&page, object);
        self.write_page(&page, object, tree);
        self.queue.extend(page.objects.iter().copied());
        while let Some(object) = self.queue.pop() {
            self.write_object(object);
        }
        self.write_fonts();
        #[cfg(feature = "opentype")]
        self.native.finish(&mut self.writer)?;
        let pages_attr = text(&self.document.params.pages_attr);
        self.writer.set(
            tree,
            bytes_of(&format!(
                "<<\n/Type /Pages\n{pages_attr}\n/Count 1\n/Kids [{object} 0 R]\n>>"
            )),
        );
        let mut catalog = format!("<<\n/Type /Catalog\n/Pages {tree} 0 R\n");
        if let Some(names) = self.write_names() {
            let _ = writeln!(catalog, "/Names {names} 0 R");
        }
        self.write_threads(&mut catalog);
        catalog.push_str(">>");
        let catalog = self.write_file_part("catalog", catalog);
        let trailer = format!("/Root {catalog} 0 R");
        Ok((self.writer.finish(&trailer), self.set))
    }

    fn write_page_node(&mut self, node: usize, count: usize, kids: &[usize], more: &str) {
        self.writer.set(
            node,
            bytes_of(&format!(
                "<<\n/Type /Pages\n{more}\n/Count {count}\n/Kids [{}]\n>>",
                object_list(kids)
            )),
        );
    }

    /// An object for one of `count` nodes of the page tree at the same height.
    fn tree_node(&mut self, count: usize) -> usize {
        if count == 1 {
            self.file_part("pages")
        } else {
            self.writer.reserve()
        }
    }

    /// The object for a part of the file, which `\special` can refer to.
    fn file_part(&mut self, name: &str) -> usize {
        let state = self.document.state;
        match state.special.names.get(name.as_bytes()) {
            Some(named) if matches!(state.object(named.object), Some(Object::Part(_))) => {
                named.object as usize
            }
            _ => self.writer.reserve(),
        }
    }

    fn write_file_part(&mut self, name: &str, body: impl Into<Vec<u8>>) -> usize {
        let object = self.file_part(name);
        self.writer.set(object, body);
        object
    }

    /// Queues the objects that some PDF code refers to.
    fn follow(&mut self, code: &[u8]) {
        if !self.document.params.follow_references {
            return;
        }
        let state = self.document.state;
        self.queue.extend(references(code).filter(|&number| {
            matches!(
                state.object(number),
                Some(Object::Raw(_) | Object::Form(_) | Object::Image(_))
            )
        }));
    }

    /// Queues what does not belong to a page.
    fn follow_document(&mut self) {
        let state = self.document.state;
        for code in [&state.catalog, &state.info, &state.names, &state.trailer] {
            self.follow(code);
        }
        self.follow(&self.document.params.pages_attr);
        for &number in state.outlines.iter() {
            if let Some(Object::Outline(outline)) = state.object(number) {
                self.follow(outline.attr.as_deref().unwrap_or_default());
                if let Action::User(data) = &*outline.action {
                    self.follow(data);
                }
            }
        }
    }

    /// The number of the font dictionary for a real font.
    fn font_use(&mut self, real: usize, engine: i32) -> Option<usize> {
        let font = &self.set.fonts[real];
        let program = font.program.clone()?;
        // Each size of a bitmap font is a font of its own.
        let name = match &program.bitmap {
            Some(bitmap) => bitmap.name.clone(),
            None => font.tfm.clone(),
        };
        let index = match self.use_index.get(&name) {
            Some(&index) => index,
            None => {
                let extend = program.entry.extend;
                let number = self.font_number(engine, &font.tfm);
                let widths = font
                    .widths
                    .widths
                    .iter()
                    .map(|&width| {
                        let width = f64::from(width) / 1_048_576.0 * 1000.0 / extend;
                        (width * 10.0).round() / 10.0
                    })
                    .collect();
                self.uses.push(FontUse {
                    name: name.clone(),
                    number,
                    program,
                    codes: BTreeSet::new(),
                    metrics: font.widths.clone(),
                    widths,
                    engine: BTreeSet::new(),
                });
                self.use_index.insert(name, self.uses.len() - 1);
                self.uses.len() - 1
            }
        };
        self.uses[index].engine.insert(engine);
        Some(index)
    }

    /// The number of a font in resource names. Fonts with the same metrics share one;
    /// `\pdffontname` may have fixed it. Fonts behind virtual ones come after all others.
    fn font_number(&self, engine: i32, tfm: &str) -> i32 {
        let is_known = |font: i32| {
            let known = self.document.fonts.get(font as usize);
            known.is_some_and(|font| font.tfm == tfm)
        };
        let mut fixed = self.document.state.font_objects.keys().copied();
        if let Some(font) = fixed.find(|&font| is_known(font)) {
            font
        } else if is_known(engine) {
            engine
        } else {
            let last = self.document.fonts.len() as i32 - 1;
            let used = self.uses.iter().map(|font| font.number);
            used.fold(last, i32::max) + 1
        }
    }

    fn content(&mut self, page: &Page, used: &mut Used) -> Vec<u8> {
        let mut content = Content {
            out: String::new(),
            digits: self.document.params.decimal_digits,
            height: page.height,
            origin: (0.0, 0.0),
            saved: Vec::new(),
            text: None,
        };
        if let Some(mag) = page.mag {
            let scale = number(f64::from(mag) / 1000.0, 3);
            let _ = writeln!(content.out, "{scale} 0 0 {scale} 0 0 cm");
        }
        let mut drawn = Vec::new();
        for op in &page.ops {
            match op {
                #[cfg(feature = "opentype")]
                PageOp::Native(run) => {
                    self.native
                        .draw(run, &mut content, &mut self.writer, &mut used.native);
                }
                PageOp::Chars {
                    font,
                    v,
                    start,
                    end,
                } => {
                    let Some(engine) = self.document.fonts.get(*font as usize) else {
                        continue;
                    };
                    let real = self.set.font(&engine.tfm, engine.size, engine.expand);
                    for char in &page.chars[*start as usize..*end as usize] {
                        drawn.clear();
                        self.set.draw(
                            Glyph {
                                font: real,
                                code: char.code,
                                h: char.h + engine.shift,
                                v: *v,
                            },
                            &mut drawn,
                        );
                        for item in &drawn {
                            self.draw(item, *font, &mut content, used);
                        }
                    }
                }
                PageOp::Rule {
                    h,
                    v,
                    width,
                    height,
                    ..
                } => content.rule(*h, *v, *width, *height),
                PageOp::Literal { mode, h, v, data } => content.literal(*mode, *h, *v, data),
                PageOp::Save { h, v } => {
                    content.set_origin(*h, *v);
                    content.out.push_str("q\n");
                    content.saved.push(content.origin);
                }
                PageOp::Restore { h, v } => {
                    content.set_origin(*h, *v);
                    content.out.push_str("Q\n");
                    content.origin = content.saved.pop().unwrap_or(content.origin);
                }
                PageOp::SetMatrix { h, v, data } => {
                    content.set_origin(*h, *v);
                    let _ = writeln!(content.out, "{} 0 0 cm", text(data));
                }
                PageOp::Object {
                    object,
                    h,
                    v,
                    width,
                    height,
                    ..
                } => {
                    content.end_text();
                    let (x, y) = content.point(*h, *v);
                    let (name, matrix) = match self.document.state.object(*object) {
                        #[cfg(feature = "opentype")]
                        Some(Object::Image(image)) if self.document.params.xetex_pictures => (
                            format!("Im{}", image.name),
                            image.xdv_placement(x, y, *width, *height),
                        ),
                        Some(Object::Image(image)) => (
                            format!("Im{}", image.name),
                            image.info.placement(x, y, bp(*width), bp(*height)),
                        ),
                        Some(Object::Form(form)) => {
                            let (x, y) = if form.placed_by_origin {
                                (x - bp(form.origin.0), y - bp(form.origin.1))
                            } else {
                                (x, y)
                            };
                            (format!("Fm{}", form.name), [1.0, 0.0, 0.0, 1.0, x, y])
                        }
                        _ => continue,
                    };
                    let matrix = matrix.map(|value| number(value, 5)).join(" ");
                    let _ = writeln!(content.out, "q\n{matrix} cm\n/{name} Do\nQ");
                    used.objects.insert(*object);
                }
            }
        }
        content.end_text();
        bytes_of(&content.out)
    }

    fn draw(&mut self, item: &Drawn, engine: i32, content: &mut Content, used: &mut Used) {
        match item {
            Drawn::Glyph(glyph) => {
                let Some(index) = self.font_use(glyph.font, engine) else {
                    return;
                };
                let real = &self.set.fonts[glyph.font];
                let entry = &self.uses[index].program.entry;
                let font = TextFont {
                    index,
                    number: self.uses[index].number,
                    size: bp(real.size),
                    matrix: (
                        entry.extend * (1.0 + f64::from(real.expand) / 1000.0),
                        entry.slant,
                    ),
                };
                let width = self.uses[index].widths[usize::from(glyph.code)];
                content.glyph(&font, glyph.code, width, glyph.h, glyph.v);
                self.uses[index].codes.insert(glyph.code);
                used.fonts.insert(index);
            }
            Drawn::Rule {
                h,
                v,
                width,
                height,
            } => content.rule(*h, *v, *width, *height),
            Drawn::Special { h, v, data } => {
                if let Some(data) = data.strip_prefix(b"pdf:") {
                    content.literal(LiteralMode::SetOrigin, *h, *v, data);
                }
            }
        }
    }

    /// The resources of `page`, which can be the contents of a form.
    fn resources(&mut self, used: &Used, extra: Option<&[u8]>, page: &Page) -> String {
        let mut out = String::from("<<\n");
        for extra in extra.iter().chain(&page.resources.as_deref()) {
            self.follow(extra);
            out.push_str(&text(extra));
            out.push('\n');
        }
        let more_fonts = page.more_fonts.as_deref();
        let more_objects = page.more_objects.as_deref();
        let has_fonts = !used.fonts.is_empty();
        #[cfg(feature = "opentype")]
        let has_fonts = has_fonts || !used.native.is_empty();
        if has_fonts || more_fonts.is_some() {
            out.push_str("/Font <<");
            if let Some(more) = more_fonts {
                self.follow(more);
                out.push(' ');
                out.push_str(&text(more));
            }
            #[cfg(feature = "opentype")]
            self.native.resources(&mut out, &used.native);
            for &font in &used.fonts {
                let object = self.font_dictionary(font);
                let _ = write!(out, " /F{} {object} 0 R", self.uses[font].number);
            }
            out.push_str(" >>\n");
        }
        #[cfg(feature = "opentype")]
        self.native.transparency(&mut out, &used.native);
        if !used.objects.is_empty() || more_objects.is_some() {
            out.push_str("/XObject <<");
            if let Some(more) = more_objects {
                self.follow(more);
                out.push(' ');
                out.push_str(&text(more));
            }
            for &object in &used.objects {
                let name = match self.document.state.object(object) {
                    Some(Object::Image(image)) => format!("Im{}", image.name),
                    Some(Object::Form(form)) => format!("Fm{}", form.name),
                    _ => continue,
                };
                let _ = write!(out, " /{name} {object} 0 R");
                self.queue.push(object);
            }
            out.push_str(" >>\n");
        }
        if self.document.params.proc_sets {
            let images = used.objects.iter().filter_map(|&object| {
                match self.document.state.object(object) {
                    Some(Object::Image(image)) => Some(image.info.color_procedures()),
                    _ => None,
                }
            });
            let images: BTreeSet<&str> = images.flatten().copied().collect();
            let text = has_fonts.then_some("/Text");
            out.push_str("/ProcSet [ /PDF");
            for name in text.into_iter().chain(images) {
                let _ = write!(out, " {name}");
            }
            out.push_str(" ]\n");
        }
        out.push_str(">>");
        out
    }

    /// Object number of a font dictionary: the one that the document asked for,
    /// if it did.
    fn font_dictionary(&mut self, font: usize) -> usize {
        let key = format!("\0{}", self.uses[font].name);
        if let Some(&object) = self.use_index.get(&key) {
            return object;
        }
        let state = self.document.state;
        let object = self.uses[font]
            .engine
            .iter()
            .find_map(|engine| state.font_objects.get(engine))
            .map_or_else(|| self.writer.reserve(), |&object| object as usize);
        self.use_index.insert(key, object);
        object
    }

    /// A dimension in PDF units with `\pdfdecimaldigits`.
    fn dimension(&self, value: i32) -> String {
        number(bp(value), self.document.params.decimal_digits)
    }

    fn write_resources(&mut self, page: &Page, resources: Vec<u8>) -> usize {
        match page.resources_object {
            Some(object) => {
                self.writer.set(object as usize, resources);
                object as usize
            }
            None => self.writer.add(resources),
        }
    }

    fn write_page(&mut self, page: &Page, object: usize, tree: usize) {
        let mut used = Used::default();
        let data = self.content(page, &mut used);
        let contents = self.writer.add_stream("", data);
        let resources = bytes_of(&self.resources(&used, None, page));
        let resources = self.write_resources(page, resources);
        let attr = page.attr.as_deref().unwrap_or_default();
        self.follow(attr);
        let mut dictionary =
            format!("<<\n/Type /Page\n/Contents {contents} 0 R\n/Resources {resources} 0 R\n");
        if !has_key(attr, "/MediaBox") {
            let [width, height] = page
                .size_bp()
                .map(|v| number(v, self.document.params.decimal_digits));
            let _ = writeln!(dictionary, "/MediaBox [0 0 {width} {height}]");
        }
        if !attr.is_empty() {
            dictionary.push_str(&text(attr));
            dictionary.push('\n');
        }
        let _ = writeln!(dictionary, "/Parent {tree} 0 R");
        let image = page
            .group
            .and_then(|image| self.document.state.object(image));
        if let Some(Object::Image(image)) = image
            && !has_key(attr, "/Group")
            && let Some(group) = match image.info.group {
                Some(GroupKind::Bitmap) if self.bitmap_group.is_some() => self.bitmap_group,
                _ => image.info.write_group(&mut self.writer, &mut self.copies),
            }
        {
            if image.info.group == Some(GroupKind::Bitmap) {
                self.bitmap_group = Some(group);
            }
            let _ = writeln!(dictionary, "/Group {group} 0 R");
        }
        if !page.beads.is_empty() {
            let mut list = Vec::new();
            for bead in &page.beads {
                let index = self.article(&bead.id);
                let article = &mut self.places.threads[index];
                if bead.attr.is_some() {
                    article.attr = bead.attr.clone();
                }
                let number = self.writer.reserve();
                let rect = self.writer.add(format!("[{}]", rectangle(bead.rect, page)));
                article.beads.push(Bead {
                    object: number,
                    page: object,
                    rect,
                });
                list.push(number);
            }
            let _ = writeln!(dictionary, "/B [{}]", object_list(&list));
        }
        if !page.annotations.is_empty() {
            let mut list = Vec::new();
            for annotation in &page.annotations {
                let body = match &annotation.spec {
                    Spec::Annotation { data, .. } => text(data),
                    Spec::Link { attr, action, .. } => {
                        let attr = attr.as_deref().map(text).unwrap_or_default();
                        match &**action {
                            Action::User(data) => format!("{attr}\n{}", text(data)),
                            other => format!("/Subtype /Link\n{attr}\n/A {}", self.action(other)),
                        }
                    }
                    _ => continue,
                };
                self.follow(&bytes_of(&body));
                let rect = rectangle(annotation.rect, page);
                let object = match annotation.object {
                    0 => self.writer.reserve(),
                    object => object as usize,
                };
                self.writer.set(
                    object,
                    bytes_of(&format!("<<\n/Type /Annot\n{body}\n/Rect [{rect}]\n>>")),
                );
                list.push(format!("{object} 0 R"));
            }
            let _ = writeln!(dictionary, "/Annots [{}]", list.join(" "));
        }
        dictionary.push_str(">>");
        self.writer.set(object, bytes_of(&dictionary));
    }

    fn action(&mut self, action: &Action) -> String {
        let window = |new_window: &Option<bool>| match new_window {
            Some(new) => format!(" /NewWindow {new}"),
            None => String::new(),
        };
        match action {
            Action::User(data) => text(data),
            Action::Goto {
                file: Some(file),
                target,
                new_window,
            } => {
                let dest = match target {
                    Target::Dest(DestId::Name(name)) => string(name),
                    Target::Dest(DestId::Number(id)) => format!("({id})"),
                    Target::Page(page, view) => format!("[{} {}]", page - 1, text(view)),
                };
                format!(
                    "<< /S /GoToR /F {} /D {dest}{} >>",
                    string(file),
                    window(new_window)
                )
            }
            Action::Goto {
                file: None, target, ..
            } => match self.place(target) {
                Ok(dest) => format!("<< /S /GoTo /D {dest} >>"),
                Err(dest) => {
                    let file = self.places.whole.as_ref().map_or("", |whole| &whole.0);
                    format!("<< /S /GoToR /F ({file}) /D {dest} >>")
                }
            },
            Action::Thread { file, id } => {
                let target = if let Some(file) = file {
                    let target = match id {
                        DestId::Name(name) => string(name),
                        DestId::Number(id) => id.to_string(),
                    };
                    format!("/F {} /D {target}", string(file))
                } else {
                    let index = self.article(id);
                    match id {
                        DestId::Name(name) => format!("/D {}", string(name)),
                        DestId::Number(_) => {
                            format!("/D {} 0 R", self.places.threads[index].object)
                        }
                    }
                };
                format!("<< /S /Thread {target} >>")
            }
        }
    }

    /// The index of the article in order of creation.
    fn article(&mut self, id: &DestId) -> usize {
        if let Some(&index) = self.places.thread_ids.get(id) {
            return index;
        }
        let index = self.places.threads.len();
        self.places.thread_ids.insert(id.clone(), index);
        self.places.threads.push(Article {
            object: self.writer.reserve(),
            id: id.clone(),
            attr: None,
            beads: Vec::new(),
        });
        index
    }

    /// An article is a circular doubly linked list. Only its first bead refers
    /// to the article. The same code closes lists for a single-page preview.
    fn write_threads(&mut self, catalog: &mut String) {
        if self.places.threads.is_empty() {
            return;
        }
        let mut objects = Vec::new();
        for article in self.places.threads.iter().rev() {
            let object = article.object;
            let title = match &article.id {
                DestId::Name(name) => text(name),
                DestId::Number(id) => id.to_string(),
            };
            let beads = &article.beads;
            let first = if let Some(first) = beads.first() {
                let n = beads.len();
                for (i, bead) in beads.iter().enumerate() {
                    let thread = if i == 0 {
                        format!("/T {object} 0 R ")
                    } else {
                        String::new()
                    };
                    let prev = beads[(i + n - 1) % n].object;
                    let next = beads[(i + 1) % n].object;
                    self.writer.set(
                        bead.object,
                        format!(
                            "<< {thread}/V {prev} 0 R /N {next} 0 R /P {} 0 R /R {} 0 R >>",
                            bead.page, bead.rect
                        ),
                    );
                }
                first.object
            } else {
                // A reference with no matching bead gets the whole first page.
                // Its rectangle is direct and it is absent from the page's /B.
                let Some((index, page)) = self
                    .places
                    .pages
                    .iter()
                    .enumerate()
                    .find_map(|(index, page)| page.map(|object| (index, object)))
                else {
                    continue;
                };
                let Some(sheet) = self.document.state.pages.get(index) else {
                    continue;
                };
                let name = match &article.id {
                    DestId::Name(_) => format!("name{{{title}}}"),
                    DestId::Number(_) => format!("num{title}"),
                };
                self.warnings.push(format!(
                    "(thread): destination {name} has been referenced but does not exist, replaced by a fixed one"
                ));
                let [width, height] = sheet
                    .size_bp()
                    .map(|v| number(v, self.document.params.decimal_digits));
                let bead = self.writer.reserve();
                self.writer.set(bead, format!(
                    "<< /T {object} 0 R /V {bead} 0 R /N {bead} 0 R /P {page} 0 R /R [0 0 {width} {height}] >>"
                ));
                bead
            };
            let info = match &article.attr {
                Some(attr) => text(attr),
                None => format!("/I << /Title ({title}) >>"),
            };
            self.writer
                .set(object, bytes_of(&format!("<< {info} /F {first} 0 R >>")));
            objects.push(object);
        }
        let list = self.writer.add(format!("[{}]", object_list(&objects)));
        let _ = writeln!(catalog, "/Threads {list} 0 R");
    }

    /// A destination in this file, or `Err` with one in the whole document.
    fn place(&mut self, target: &Target) -> Result<String, String> {
        match target {
            Target::Dest(id) => {
                if let Some(object) = self.places.dests.get(id) {
                    return Ok(match id {
                        DestId::Name(name) => string(name),
                        DestId::Number(_) => format!("{object} 0 R"),
                    });
                }
                if let Some((_, dests)) = &self.places.whole
                    && let Some((page, view)) = dests.get(id)
                {
                    return Err(format!("[{page} {view}]"));
                }
                let name = match id {
                    DestId::Name(name) => format!("name{{{}}}", text(name)),
                    DestId::Number(id) => format!("num{id}"),
                };
                self.warnings.push(format!(
                    "(dest): {name} has been referenced but does not exist, \
                     replaced by a fixed one"
                ));
                match self.places.pages.iter().flatten().next() {
                    Some(page) => Ok(format!("[{page} 0 R /Fit]")),
                    None => Ok("null".into()),
                }
            }
            Target::Page(page, view) => {
                let index = (*page - 1).max(0) as usize;
                match self.places.pages.get(index) {
                    Some(Some(object)) => Ok(format!("[{object} 0 R {}]", text(view))),
                    _ if self.places.whole.is_some() => Err(format!("[{index} {}]", text(view))),
                    _ => Ok("null".into()),
                }
            }
        }
    }

    /// Writes the destinations of a page; the first one with a name wins.
    fn write_dests(&mut self, page: &Page, object: usize) {
        for dest in &page.dests {
            if self.places.dests.contains_key(&dest.id) {
                continue;
            }
            let array = match dest.kind {
                DestKind::Object(array) => {
                    self.queue.push(array);
                    format!("{array} 0 R")
                }
                _ => format!("[{object} 0 R {}]", view(dest, page)),
            };
            let number = self.writer.add(match &dest.id {
                DestId::Name(_) => format!("<< /D {array} >>"),
                DestId::Number(_) => array,
            });
            self.places.dests.insert(dest.id.clone(), number);
        }
    }

    fn write_object(&mut self, number: i32) {
        let target = number as usize;
        if self.writer.is_set(target) || !self.form_done.insert(number) {
            return;
        }
        let state = self.document.state;
        match state.object(number) {
            Some(Object::Raw(raw)) => match &raw.stream {
                Some(attr) => {
                    self.follow(attr);
                    self.writer
                        .set_stream(target, attr.to_vec(), raw.data.to_vec());
                }
                None => {
                    self.follow(&raw.data);
                    self.writer.set(target, raw.data.to_vec());
                }
            },
            Some(Object::Image(image)) => {
                let attr = image.attr.as_deref().map(text).unwrap_or_default();
                self.follow(image.attr.as_deref().unwrap_or_default());
                let done = image.info.embed(
                    &mut self.writer,
                    target,
                    &attr,
                    image.color_space,
                    image.gamma,
                    &mut self.copies,
                );
                if let Err(error) = done {
                    self.warnings
                        .push(format!("(image): {}: {error}", image.info.path));
                    self.writer.set_stream(
                        target,
                        "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
                        Vec::new(),
                    );
                }
            }
            Some(Object::Form(form)) => {
                let Some(contents) = form.contents.clone() else {
                    return;
                };
                let mut used = Used::default();
                let data = self.content(&contents, &mut used);
                let resources = self.resources(&used, form.resources.as_deref(), &contents);
                let resources = self.write_resources(&contents, bytes_of(&resources));
                self.follow(form.attr.as_deref().unwrap_or_default());
                let dictionary = format!(
                    "/Type /XObject\n/Subtype /Form\n{}\n/BBox [0 0 {} {}]\n/FormType 1\n\
                     /Matrix [1 0 0 1 0 0]\n/Resources {resources} 0 R",
                    form.attr.as_deref().map(text).unwrap_or_default(),
                    self.dimension(form.width),
                    self.dimension(form.height.wrapping_add(form.depth)),
                );
                self.writer.set_stream(target, bytes_of(&dictionary), data);
                self.queue.extend(contents.objects.iter().copied());
            }
            _ => {}
        }
    }

    /// List the files that supplied glyphs, ordered by base name. A slanted
    /// or extended face is a separate entry even when the PDF shares its data.
    fn font_files(&self) -> Vec<String> {
        let mut files = BTreeMap::new();
        for font in &self.uses {
            let program = &font.program;
            let entry = &program.entry;
            let path = &program.path;
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            let key = (name, entry.slant.to_bits(), entry.extend.to_bits());
            files.entry(key).or_insert_with(|| {
                let path = crate::state::Engine::shown_path(path);
                if program.bitmap.is_some() {
                    format!(" <{path}>")
                } else if entry.full {
                    format!("<<{path}>>")
                } else {
                    format!("<{path}>")
                }
            });
        }
        files.into_values().collect()
    }

    fn write_fonts(&mut self) {
        // Fonts with the same font file share the subset, and those with the same
        // encoding file share the dictionary with the names that they use.
        let mut glyphs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut encodings: BTreeMap<String, (usize, BTreeMap<u8, String>)> = BTreeMap::new();
        for font in &self.uses {
            let (entry, encoding) = (&font.program.entry, &font.program.encoding);
            let names = font.codes.iter();
            let names =
                names.filter_map(|&code| Some((code, encoding[usize::from(code)].clone()?)));
            let names: Vec<_> = names.collect();
            if let Some(file) = &entry.encoding_file {
                let (_, codes) = encodings
                    .entry(file.clone())
                    .or_insert_with(|| (self.writer.reserve(), BTreeMap::new()));
                codes.extend(font.codes.iter().map(|&code| (code, ".notdef".to_owned())));
                codes.extend(names.iter().cloned());
            }
            let file = entry.font_file.clone().unwrap_or_default();
            let shared = glyphs.entry(file).or_default();
            shared.extend(names.into_iter().map(|(_, name)| name));
        }
        for (object, codes) in encodings.values() {
            let mut differences = String::new();
            let mut previous = None;
            for (&code, name) in codes {
                if previous.is_none_or(|previous: u8| previous.checked_add(1) != Some(code)) {
                    let _ = write!(differences, " {code}");
                }
                let _ = write!(differences, "/{name}");
                previous = Some(code);
            }
            let dictionary = format!("<<\n/Type /Encoding\n/Differences [{differences} ]\n>>");
            self.writer.set(*object, bytes_of(&dictionary));
        }
        let mut descriptors: HashMap<String, (usize, String)> = HashMap::new();
        for index in 0..self.uses.len() {
            let object = self.font_dictionary(index);
            let font = &self.uses[index];
            let program = font.program.clone();
            if let Some(bitmap) = &program.bitmap {
                let dictionary = bytes_of(&self.bitmap_font(index, bitmap));
                self.set_font_object(index, object, dictionary);
                continue;
            }
            let file = program.entry.font_file.clone().unwrap_or_default();
            let (descriptor, base_font) = match descriptors.get(&file) {
                Some(done) => done.clone(),
                None => {
                    let metrics = font.metrics.clone();
                    let done = self.write_descriptor(&program, &glyphs[&file], &metrics);
                    descriptors.insert(file, done.clone());
                    done
                }
            };
            let font = &self.uses[index];
            let first = font.codes.first().copied().unwrap_or(0);
            let last = font.codes.last().copied().unwrap_or(0);
            let widths: Vec<String> = (first..=last)
                .map(|code| number(font.widths[usize::from(code)], 1))
                .collect();
            let widths = self.writer.add(format!("[{}]", widths.join(" ")));
            let subtype = if program.type1.is_some() {
                "Type1"
            } else {
                "TrueType"
            };
            let mut dictionary = format!(
                "<<\n/Type /Font\n/Subtype /{subtype}\n/BaseFont /{base_font}\n\
                 /FontDescriptor {descriptor} 0 R\n/FirstChar {first}\n/LastChar {last}\n"
            );
            let _ = writeln!(dictionary, "/Widths {widths} 0 R");
            if let Some(file) = &program.entry.encoding_file {
                let _ = writeln!(dictionary, "/Encoding {} 0 R", encodings[file].0);
            }
            let state = self.document.state;
            let attrs = self.font_attrs(index);
            if let Some(attr) = attrs.first() {
                dictionary.push_str(attr);
                dictionary.push('\n');
            }
            if self.document.params.to_unicode
                && !attrs.iter().any(|attr| attr.contains("/ToUnicode"))
            {
                let cmap = to_unicode_cmap(font, &state.glyph_to_unicode);
                let cmap = self.writer.add_stream("", cmap.into_bytes());
                let _ = writeln!(dictionary, "/ToUnicode {cmap} 0 R");
            }
            dictionary.push_str(">>");
            self.set_font_object(index, object, bytes_of(&dictionary));
        }
        for &object in self.document.state.font_objects.values() {
            if !self.writer.is_set(object as usize) {
                self.writer.set(object as usize, "null");
            }
        }
    }

    /// The texts of `\pdffontattr` for the fonts with this name.
    fn font_attrs(&self, index: usize) -> Vec<String> {
        let attrs = &self.document.state.font_attrs;
        let engine = self.uses[index].engine.iter();
        engine
            .filter_map(|font| attrs.get(font))
            .map(|attr| text(attr))
            .collect()
    }

    /// Sets the font dictionary, also at the numbers that `\pdffontobjnum` gave.
    fn set_font_object(&mut self, index: usize, object: usize, dictionary: Vec<u8>) {
        for engine in &self.uses[index].engine {
            if let Some(&other) = self.document.state.font_objects.get(engine) {
                self.writer.set(other as usize, dictionary.clone());
            }
        }
        self.writer.set(object, dictionary);
    }

    /// The dictionary of a Type 3 font. Each character is an image that takes the
    /// current color.
    fn bitmap_font(&mut self, index: usize, bitmap: &BitmapFont) -> String {
        let font = &self.uses[index];
        let codes: Vec<u8> = font.codes.iter().copied().collect();
        let widths = font.widths.clone();
        let (mut procedures, mut differences) = (String::new(), String::new());
        let mut area = [0.0_f64; 4];
        for &code in &codes {
            let width = number(widths[usize::from(code)], 2);
            let mut contents = Vec::new();
            match bitmap.chars.get(&code).filter(|char| char.width > 0) {
                Some(char) => {
                    let size = |pixels: i32| f64::from(pixels) * bitmap.pixel;
                    let (left, top) = (size(-char.left), size(char.top));
                    let (across, up) = (size(char.width as i32), size(char.height as i32));
                    let corners = [left, top - up, left + across, top];
                    area = [
                        area[0].min(corners[0]),
                        area[1].min(corners[1]),
                        area[2].max(corners[2]),
                        area[3].max(corners[3]),
                    ];
                    let corners = corners.map(|value| number(value, 3));
                    let start = format!(
                        "{width} 0 {} d1\n{} 0 0 {} {} {} cm\nBI /W {} /H {} /IM true /D [1 0] ID ",
                        corners.join(" "),
                        number(across, 3),
                        number(up, 3),
                        corners[0],
                        corners[1],
                        char.width,
                        char.height,
                    );
                    contents.extend_from_slice(start.as_bytes());
                    contents.extend_from_slice(&char.rows);
                    contents.extend_from_slice(b"\nEI");
                }
                None => contents.extend_from_slice(format!("{width} 0 0 0 0 0 d1").as_bytes()),
            }
            let procedure = self.writer.add_stream("", contents);
            let _ = write!(procedures, " /a{code} {procedure} 0 R");
            let _ = write!(differences, " {code}/a{code}");
        }
        let (first, last) = (codes[0], codes[codes.len() - 1]);
        let widths: Vec<String> = (first..=last)
            .map(|code| match codes.binary_search(&code) {
                Ok(_) => number(widths[usize::from(code)], 2),
                Err(_) => "0".to_owned(),
            })
            .collect();
        let attr = self.font_attrs(index).into_iter().next();
        format!(
            "<<\n/Type /Font\n/Subtype /Type3\n/FontMatrix [0.001 0 0 0.001 0 0]\n\
             /FontBBox [{}]\n/Resources << /ProcSet [ /PDF /ImageB ] >>\n\
             /FirstChar {first}\n/LastChar {last}\n/Widths [{}]\n\
             /Encoding << /Type /Encoding /Differences [{differences} ] >>\n\
             /CharProcs <<{procedures} >>\n{}>>",
            area.map(|value| number(value, 0)).join(" "),
            widths.join(" "),
            attr.map_or(String::new(), |attr| attr + "\n"),
        )
    }

    /// Writes the font file and its descriptor; returns the name to use.
    fn write_descriptor(
        &mut self,
        program: &FontProgram,
        glyphs: &BTreeSet<String>,
        metrics: &TfmWidths,
    ) -> (usize, String) {
        let fallback = program
            .entry
            .ps_name
            .clone()
            .unwrap_or_else(|| "Unknown".into());
        let (name, key, file, metrics) = match (&program.type1, &program.other) {
            (Some(font), _) => {
                let (tag, used);
                if program.entry.full {
                    tag = String::new();
                    used = font.glyph_names().map(str::to_owned).collect();
                } else {
                    tag = subset_tag(&font.font_name, glyphs);
                    used = glyphs.clone();
                }
                let subset = self.set.cache.subset(font, &tag, &used);
                let file = self.writer.add_stream(
                    format!(
                        "/Length1 {}\n/Length2 {}\n/Length3 {}",
                        subset.length1, subset.length2, subset.length3
                    ),
                    subset.data.clone(),
                );
                let name = if tag.is_empty() {
                    font.font_name.clone()
                } else {
                    format!("{tag}+{}", font.font_name)
                };
                let thousandths = |value: f64| (value * 1000.0).round() as i32;
                let size = |fraction: i32| thousandths(f64::from(fraction) / 1_048_576.0);
                let mut metrics = format!(
                    "/FontBBox [{}]\n/ItalicAngle {}\n/Ascent {}\n/Descent {}\n\
                     /CapHeight {}\n/XHeight {}\n/StemV {}",
                    font.font_bbox.map(|value| number(value, 0)).join(" "),
                    number(font.italic_angle.trunc(), 0),
                    size(metrics.heights[usize::from(b'h')]),
                    -size(metrics.depths[usize::from(b'y')]),
                    size(metrics.heights[usize::from(b'H')]),
                    size(metrics.x_height),
                    number(font.stem_v().unwrap_or(0.0), 0),
                );
                if self.document.params.char_sets && !program.entry.full {
                    metrics.push_str("\n/CharSet (");
                    for glyph in glyphs.iter().filter(|&glyph| glyph != ".notdef") {
                        let _ = write!(metrics, "/{glyph}");
                    }
                    metrics.push(')');
                }
                (name, "FontFile", file, metrics)
            }
            (None, Some(data)) => {
                let file = self
                    .writer
                    .add_stream(format!("/Length1 {}", data.len()), data.to_vec());
                let metrics = "/FontBBox [0 -250 1000 1000]\n/ItalicAngle 0\n/Ascent 1000\n\
                               /Descent -250\n/CapHeight 700\n/StemV 80"
                    .to_owned();
                (fallback, "FontFile2", file, metrics)
            }
            (None, None) => (fallback, "FontFile", 0, String::new()),
        };
        let mut dictionary =
            format!("<<\n/Type /FontDescriptor\n/FontName /{name}\n/Flags 4\n{metrics}\n");
        if file != 0 {
            let _ = writeln!(dictionary, "/{key} {file} 0 R");
        }
        dictionary.push_str(">>");
        (self.writer.add(bytes_of(&dictionary)), name)
    }

    /// Adds empty entries if the level of `next` is more than one below the last one.
    fn fill_outline_levels(&mut self, entries: &mut Vec<(usize, Arc<Outline>)>, next: &Outline) {
        let last = entries.last().and_then(|(_, outline)| outline.level);
        let (Some(last), Some(next)) = (last, next.level) else {
            return;
        };
        for level in (last + 1..next).take(100) {
            let outline = Outline {
                attr: Some(b"/C [1 0 0] /F 1"[..].into()),
                action: Arc::new(Action::User(Arc::default())),
                count: -1,
                title: b"(<No Title>)"[..].into(),
                level: Some(level),
            };
            entries.push((self.writer.reserve(), Arc::new(outline)));
        }
    }

    fn write_outlines(&mut self) -> Option<usize> {
        let state = self.document.state;
        let mut entries: Vec<(usize, Arc<Outline>)> = Vec::new();
        for &number in state.outlines.iter() {
            if let Some(Object::Outline(outline)) = state.object(number) {
                self.fill_outline_levels(&mut entries, outline);
                entries.push((number as usize, outline.clone()));
            }
        }
        if entries.is_empty() {
            return None;
        }
        let root = self.writer.reserve();
        // Children of each entry; the last item stands for the root.
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); entries.len() + 1];
        let mut parents = vec![entries.len(); entries.len()];
        let mut open: Vec<(usize, i32)> = Vec::new();
        for (index, (_, outline)) in entries.iter().enumerate() {
            if let Some(level) = outline.level {
                while open.last().is_some_and(|&(_, above)| above >= level) {
                    open.pop();
                }
                if let Some(&(parent, _)) = open.last() {
                    parents[index] = parent;
                }
                children[parents[index]].push(index);
                open.push((index, level));
                continue;
            }
            while open.last().is_some_and(|&(_, left)| left == 0) {
                open.pop();
            }
            if let Some((parent, left)) = open.last_mut() {
                *left -= 1;
                parents[index] = *parent;
            }
            children[parents[index]].push(index);
            if outline.count != 0 {
                open.push((index, outline.count.saturating_abs()));
            }
        }
        // Visible descendants, from the leaves upwards.
        let mut visible = vec![0; entries.len() + 1];
        for index in (0..entries.len()).rev() {
            let below = if entries[index].1.count > 0 {
                visible[index]
            } else {
                0
            };
            visible[parents[index]] += 1 + below;
        }
        for (index, (object, outline)) in entries.iter().enumerate() {
            let siblings = &children[parents[index]];
            let place = siblings
                .iter()
                .position(|&other| other == index)
                .unwrap_or(0);
            let parent = entries.get(parents[index]).map_or(root, |entry| entry.0);
            let action = self.action(&outline.action);
            let title = self.writer.add(bytes_of(&string(&outline.title)));
            let mut body = format!("<<\n/Title {title} 0 R\n");
            if outline.level.is_none() || !action.is_empty() {
                let action = self.writer.add(bytes_of(&action));
                let _ = writeln!(body, "/A {action} 0 R");
            }
            let _ = writeln!(body, "/Parent {parent} 0 R");
            if place > 0 {
                let _ = writeln!(body, "/Prev {} 0 R", entries[siblings[place - 1]].0);
            }
            if let Some(&next) = siblings.get(place + 1) {
                let _ = writeln!(body, "/Next {} 0 R", entries[next].0);
            }
            if let (Some(&first), Some(&last)) = (children[index].first(), children[index].last()) {
                let sign = if outline.count < 0 { "-" } else { "" };
                let _ = writeln!(
                    body,
                    "/First {} 0 R\n/Last {} 0 R\n/Count {sign}{}",
                    entries[first].0, entries[last].0, visible[index]
                );
            }
            if let Some(attr) = &outline.attr {
                body.push_str(&text(attr));
                body.push('\n');
            }
            body.push_str(">>");
            self.writer.set(*object, bytes_of(&body));
        }
        let top = &children[entries.len()];
        let (first, last) = (entries[*top.first()?].0, entries[*top.last()?].0);
        self.writer.set(
            root,
            format!(
                "<<\n/Type /Outlines\n/First {first} 0 R\n/Last {last} 0 R\n/Count {}\n>>",
                visible[entries.len()]
            ),
        );
        Some(root)
    }

    fn write_names(&mut self) -> Option<usize> {
        let names: Vec<(&[u8], usize)> = self
            .places
            .dests
            .iter()
            .filter_map(|(id, &object)| match id {
                DestId::Name(name) => Some((&**name, object)),
                DestId::Number(_) => None,
            })
            .collect();
        let extra = &self.document.state.names;
        if names.is_empty() && extra.is_empty() {
            return None;
        }
        let mut dictionary = String::from("<<\n");
        if !names.is_empty() {
            // Object, first and last name of each node.
            let mut nodes = Vec::new();
            for chunk in names.chunks(TREE_WIDTH) {
                let entries: Vec<String> = chunk
                    .iter()
                    .map(|(name, object)| format!("{} {object} 0 R", string(name)))
                    .collect();
                let (first, last) = (string(chunk[0].0), string(chunk[chunk.len() - 1].0));
                let leaf = self.writer.add(bytes_of(&format!(
                    "<<\n/Limits [{first} {last}]\n/Names [{}]\n>>",
                    entries.join(" ")
                )));
                nodes.push((leaf, first, last));
            }
            while nodes.len() > 1 {
                let parents = nodes.chunks(TREE_WIDTH).map(|chunk| {
                    let kids: Vec<usize> = chunk.iter().map(|node| node.0).collect();
                    let (first, last) = (chunk[0].1.clone(), chunk[chunk.len() - 1].2.clone());
                    let node = self.writer.add(bytes_of(&format!(
                        "<<\n/Limits [{first} {last}]\n/Kids [{}]\n>>",
                        object_list(&kids)
                    )));
                    (node, first, last)
                });
                nodes = parents.collect();
            }
            let root = nodes[0].0;
            let _ = writeln!(dictionary, "/Dests {root} 0 R");
        }
        dictionary.push_str(&text(extra));
        dictionary.push_str("\n>>");
        Some(self.write_file_part("names", bytes_of(&dictionary)))
    }

    /// Writes catalog and information dictionary; returns the trailer entries.
    fn write_catalog(&mut self, tree: usize) -> String {
        let state = self.document.state;
        let mut catalog = format!("<<\n/Type /Catalog\n/Pages {tree} 0 R\n");
        if let Some(outlines) = self.write_outlines() {
            let _ = writeln!(catalog, "/Outlines {outlines} 0 R");
        }
        if let Some(names) = self.write_names() {
            let _ = writeln!(catalog, "/Names {names} 0 R");
        }
        if let Some(action) = &state.open_action {
            let action = self.action(action);
            let _ = writeln!(catalog, "/OpenAction {action}");
        }
        self.warnings.sort();
        self.warnings.dedup();
        self.write_threads(&mut catalog);
        catalog.push_str(&text(&state.catalog));
        catalog.push_str("\n>>");
        let catalog = self.write_file_part("catalog", bytes_of(&catalog));
        let mut trailer = format!("/Root {catalog} 0 R");
        if !self.document.params.omit_info {
            let mut info = format!("<<\n{}\n", text(&state.info));
            if !has_key(&state.info, "/Producer") {
                info.push_str("/Producer (latexd)\n");
            }
            if !has_key(&state.info, "/Creator") {
                info.push_str("/Creator (TeX)\n");
            }
            if self.document.params.trapped && !has_key(&state.info, "/Trapped") {
                info.push_str("/Trapped /False\n");
            }
            if let Some(date) = &self.document.params.creation_date {
                for key in ["/CreationDate", "/ModDate"] {
                    if !has_key(&state.info, key) {
                        let _ = writeln!(info, "{key} ({date})");
                    }
                }
            }
            info.push_str(">>");
            let info = self.write_file_part("docinfo", bytes_of(&info));
            if self.document.params.separate_info {
                self.writer.separate_info = Some(info);
            }
            let _ = write!(trailer, "\n/Info {info} 0 R");
        }
        let id = match &state.trailer_id {
            Some(id) => md5(id),
            None => md5(format!("{:?}{}", state.info, self.places.pages.len()).as_bytes()),
        };
        let id = hex(&id);
        let id = match &state.special.file_id {
            Some(ids) => text(ids),
            None => format!("[<{id}> <{id}>]"),
        };
        let _ = write!(trailer, "\n/ID {id}\n{}", text(&state.trailer));
        trailer
    }
}

/// Unicode text for a glyph name: a listed name, `uniXXXX` or `uXXXX`, with
/// suffixes such as `.sc` removed and parts joined by `_`.
pub fn glyph_unicode(name: &str, listed: &BTreeMap<String, String>) -> Option<String> {
    let decode = |hex: &str| -> Option<String> {
        let units: Option<Vec<u16>> = (0..hex.len() / 4)
            .map(|at| u16::from_str_radix(hex.get(4 * at..4 * at + 4)?, 16).ok())
            .collect();
        String::from_utf16(&units?)
            .ok()
            .filter(|text| !text.is_empty())
    };
    if let Some(value) = listed.get(name) {
        let joined: String = value.split_whitespace().collect();
        return decode(&joined);
    }
    let base = name.split_once('.').map_or(name, |(base, _)| base);
    if base.is_empty() {
        return None;
    }
    let mut out = String::new();
    for part in base.split('_') {
        if let Some(value) = listed.get(part) {
            let joined: String = value.split_whitespace().collect();
            out.push_str(&decode(&joined)?);
        } else if let Some(hex) = part.strip_prefix("uni").filter(|hex| hex.len() >= 4) {
            out.push_str(&decode(hex)?);
        } else if let Some(hex) = part
            .strip_prefix('u')
            .filter(|hex| (4..=6).contains(&hex.len()))
        {
            out.push(char::from_u32(u32::from_str_radix(hex, 16).ok()?)?);
        } else if part.len() == 1 && part.chars().all(|ch| ch.is_ascii_alphabetic()) {
            out.push_str(part);
        } else {
            return None;
        }
    }
    Some(out)
}

fn to_unicode_cmap(font: &FontUse, listed: &BTreeMap<String, String>) -> String {
    let name = &font.name;
    let mut entries = Vec::new();
    for &code in &font.codes {
        let glyph = font.program.encoding[usize::from(code)].as_deref();
        if let Some(text) = glyph.and_then(|glyph| glyph_unicode(glyph, listed)) {
            let hex: String = text
                .encode_utf16()
                .map(|unit| format!("{unit:04X}"))
                .collect();
            entries.push(format!("<{code:02X}> <{hex}>"));
        }
    }
    let mut out = format!(
        "%!PS-Adobe-3.0 Resource-CMap\n/CIDInit /ProcSet findresource begin\n12 dict begin\n\
         begincmap\n/CIDSystemInfo\n<< /Registry (TeX)\n/Ordering ({name})\n/Supplement 0\n\
         >> def\n/CMapName /TeX-{name}-0 def\n/CMapType 2 def\n1 begincodespacerange\n\
         <00> <FF>\nendcodespacerange\n"
    );
    for chunk in entries.chunks(100) {
        let _ = writeln!(
            out,
            "{} beginbfchar\n{}\nendbfchar",
            chunk.len(),
            chunk.join("\n")
        );
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n%%EOF\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{FileKind, HostFile};
    use crate::pdf::page::PlacedAnnotation;

    struct Files;

    impl Host for Files {
        fn read(&mut self, name: &str, _kind: FileKind) -> Option<HostFile> {
            let data: &[u8] = match name {
                "cmr10.tfm" => include_bytes!("../../../tex-fonts/assets/classic/tfm/cmr10.tfm"),
                "cmr10.pfb" => include_bytes!("../../../tex-fonts/assets/classic/type1/cmr10.pfb"),
                _ => return None,
            };
            Some(HostFile {
                path: name.into(),
                data: data.into(),
            })
        }
    }

    #[test]
    fn text_links_and_literals_reach_the_file() {
        let mut state = PdfState::default();
        let mut page = Page {
            width: 200 << 16,
            height: 100 << 16,
            ..Page::default()
        };
        for (code, h) in [(b'A', 10 << 16), (b'V', 17 << 16)] {
            page.push_char(1, code, h, 50 << 16, 0);
        }
        page.ops.push(PageOp::Literal {
            mode: LiteralMode::SetOrigin,
            h: 72 * 65536,
            v: 100 << 16,
            data: Arc::from(*b"q 1 0 0 rg 0 0 5 5 re f Q"),
        });
        page.push_char(1, b'B', 80 << 16, 50 << 16, 0);
        page.ops.push(PageOp::Rule {
            h: 0,
            v: 65536,
            width: 65536,
            height: 65536,
            origin: 0,
        });
        let name = DestId::Name(Arc::from(*b"here"));
        let link = state.new_object(Object::Reserved);
        let spec = Spec::Link {
            object: link,
            attr: None,
            action: Arc::new(Action::Goto {
                file: None,
                target: Target::Dest(name.clone()),
                new_window: None,
            }),
        };
        page.annotations.push(PlacedAnnotation {
            object: link,
            rect: PageRect {
                left: 0,
                top: 0,
                right: 65536,
                bottom: 65536,
            },
            spec,
        });
        page.dests.push(PlacedDest {
            id: name,
            kind: DestKind::Xyz { zoom: None },
            rect: PageRect::default(),
        });
        state.pages.push(Arc::new(page));
        let raw = state.new_object(Object::Raw(Arc::new(crate::pdfstate::RawObject {
            stream: None,
            data: Arc::from(*b"[ 1 2 ]"),
            file: None,
        })));
        state.refer(raw);

        let fonts = [
            EngineFont::default(),
            EngineFont {
                tfm: "cmr10".into(),
                size: 10 << 16,
                expand: 0,
                shift: 0,
            },
        ];
        let document = Document {
            state: &state,
            fonts: &fonts,
            params: OutputParams {
                compress_level: 9,
                object_streams: true,
                version: (1, 5),
                decimal_digits: 3,
                bitmap_resolution: 600,
                to_unicode: false,
                pages_attr: Vec::new(),
                omit_info: false,
                creation_date: None,
                ..OutputParams::default()
            },
        };
        let mut host = Files;
        let output = write_pdf(
            &document,
            FontMap::new(b"cmr10 CMR10 <cmr10.pfb"),
            PdfCache::default(),
            Some(&mut host),
        );
        assert_eq!(output.warnings, Vec::<String>::new());
        let file = lopdf::Document::load_mem(&output.data).unwrap();
        let pages = file.get_pages();
        let content = String::from_utf8(file.get_page_content(pages[&1])).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(
            lines[..5],
            [
                "BT",
                "/F1 9.9626 Tf",
                "9.963 49.813 Td",
                "[(A)50(V)]TJ",
                "ET"
            ]
        );
        assert_eq!(lines[5], "1 0 0 1 71.731 0 cm");
        assert!(content.contains("7.97 49.813 Td"), "{content}");
        assert_eq!(
            file.get_object((raw as u32, 0))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let link = file
            .get_object((link as u32, 0))
            .unwrap()
            .as_dict()
            .unwrap();
        assert_eq!(link.get(b"Subtype").unwrap().as_name().unwrap(), b"Link");
        assert!(file.extract_text(&[1]).unwrap().contains("AV"));
    }

    /// The contents of a page, with fonts 1 and 2 for `cmr10` at 10pt and 5pt and font
    /// 3 for the first one with 1pt more space around each glyph.
    fn drawing(page: &Page) -> String {
        let mut state = PdfState::default();
        state.pages.push(Arc::new(page.clone()));
        let font = |size: i32, shift: i32| EngineFont {
            tfm: "cmr10".into(),
            size: size << 16,
            expand: 0,
            shift,
        };
        let fonts = [
            EngineFont::default(),
            font(10, 0),
            font(5, 0),
            font(10, 65536),
        ];
        let document = Document {
            state: &state,
            fonts: &fonts,
            params: OutputParams {
                compress_level: 0,
                object_streams: false,
                version: (1, 5),
                decimal_digits: 3,
                bitmap_resolution: 600,
                to_unicode: false,
                pages_attr: Vec::new(),
                omit_info: false,
                creation_date: None,
                ..OutputParams::default()
            },
        };
        let map = FontMap::new(b"cmr10 CMR10 <cmr10.pfb");
        let output = write_pdf(&document, map, PdfCache::default(), Some(&mut Files));
        let file = lopdf::Document::load_mem(&output.data).unwrap();
        let contents = file.get_page_content(file.get_pages()[&1]);
        text(&contents)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_font_without_outlines_is_drawn_with_bitmaps() {
        struct Printer(Files);
        impl Host for Printer {
            fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
                if name != "cmr10.300pk" {
                    return self.0.read(name, kind);
                }
                assert_eq!(kind, FileKind::Bitmap);
                // "A" has two rows of three pixels, one pixel right of its origin.
                let mut data = vec![247, 89, 0];
                data.extend([0; 16]);
                data.extend([
                    14 << 4,
                    9,
                    b'A',
                    0,
                    0,
                    0,
                    5,
                    3,
                    2,
                    0xFF,
                    1,
                    0b1010_1000,
                    245,
                ]);
                Some(HostFile {
                    path: name.into(),
                    data: data.into(),
                })
            }
        }
        let mut state = PdfState::default();
        let mut page = Page::default();
        page.push_char(1, b'A', 0, 0, 0);
        page.push_char(1, b'B', 65536 * 5, 0, 0);
        state.pages.push(Arc::new(page));
        let half = EngineFont {
            tfm: "cmr10".into(),
            size: 5 << 16,
            expand: 0,
            shift: 0,
        };
        let document = Document {
            state: &state,
            fonts: &[EngineFont::default(), half],
            params: OutputParams {
                compress_level: 0,
                object_streams: false,
                version: (1, 5),
                decimal_digits: 3,
                bitmap_resolution: 600,
                to_unicode: false,
                pages_attr: Vec::new(),
                omit_info: false,
                creation_date: None,
                ..OutputParams::default()
            },
        };
        let output = write_pdf(
            &document,
            FontMap::new(b""),
            PdfCache::default(),
            Some(&mut Printer(Files)),
        );
        assert_eq!(output.warnings, [""; 0]);
        let file = text(&output.data);
        // A pixel is 72.27/600pt wide, which is 24.09 thousandths of 5pt.
        let glyph = "750 0 24.09 0 96.36 48.18 d1\n72.27 0 0 48.18 24.09 0 cm\n\
                     BI /W 3 /H 2 /IM true /D [1 0] ID \u{a0}\u{40}\nEI";
        assert!(file.contains(glyph), "{file}");
        assert!(file.contains("/Widths [750 708.3]"), "{file}");
        assert!(file.contains("/Differences [ 65/a65 66/a66 ]"), "{file}");
        assert!(file.contains("708.3 0 0 0 0 0 d1"), "{file}");
    }

    #[test]
    fn a_font_at_another_size_is_selected_again() {
        let mut page = Page::default();
        for (font, h) in [(1, 0), (2, 10 << 16), (1, 15 << 16)] {
            page.push_char(font, b'A', h, 0, 0);
        }
        let drawn = drawing(&page);
        let before = drawn.split(" Tf").map(|text| text.rsplit(' ').next());
        let mut sizes: Vec<&str> = before.flatten().collect();
        sizes.pop();
        assert_eq!(sizes, ["9.9626", "4.9813", "9.9626"], "{drawn}");
    }

    #[test]
    fn letterspaced_glyphs_stand_in_the_middle_of_their_space() {
        let start = |font: i32| {
            let mut page = Page::default();
            page.push_char(font, b'A', 72 << 16, 0, 0);
            let drawn = drawing(&page);
            let words: Vec<&str> = drawn.split(" Td").next().unwrap().split(' ').collect();
            words[words.len() - 2].parse::<f64>().unwrap()
        };
        assert!((start(3) - start(1) - bp(65536)).abs() < 0.001);
    }

    #[test]
    fn thin_rules_are_strokes() {
        let rule = |width: i32, height: i32| {
            let mut page = Page::default();
            page.ops.push(PageOp::Rule {
                h: 0,
                v: 0,
                width,
                height,
                origin: 0,
            });
            drawing(&page)
        };
        let wide = "q []0 d 0 J 0.398 w 0 0.199 m 29.888 0.199 l S Q";
        assert_eq!(rule(65536 * 30, 26214), wide);
        let high = "q []0 d 0 J 0.398 w 0.199 0 m 0.199 29.888 l S Q";
        assert_eq!(rule(26214, 65536 * 30), high);
        assert_eq!(rule(65536 * 30, 65536 * 2), "0 0 29.888 1.993 re f");
    }

    #[test]
    fn single_pages_point_to_the_whole_document() {
        let mut state = PdfState::default();
        let name = DestId::Name(Arc::from(*b"second"));
        let link = state.new_object(Object::Reserved);
        let spec = Spec::Link {
            object: link,
            attr: None,
            action: Arc::new(Action::Goto {
                file: None,
                target: Target::Dest(name.clone()),
                new_window: None,
            }),
        };
        for index in 0..2 {
            let mut page = Page {
                width: 200 << 16,
                height: 100 << 16,
                ..Page::default()
            };
            page.push_char(1, b'A' + index, 10 << 16, 50 << 16, 0);
            if index == 0 {
                page.annotations.push(PlacedAnnotation {
                    object: link,
                    rect: PageRect::default(),
                    spec: spec.clone(),
                });
            } else {
                page.dests.push(PlacedDest {
                    id: name.clone(),
                    kind: DestKind::Fit,
                    rect: PageRect::default(),
                });
            }
            state.pages.push(Arc::new(page));
        }
        let fonts = [
            EngineFont::default(),
            EngineFont {
                tfm: "cmr10".into(),
                size: 10 << 16,
                expand: 0,
                shift: 0,
            },
        ];
        let document = Document {
            state: &state,
            fonts: &fonts,
            params: OutputParams {
                compress_level: 9,
                object_streams: false,
                version: (1, 5),
                decimal_digits: 3,
                bitmap_resolution: 600,
                to_unicode: false,
                pages_attr: Vec::new(),
                omit_info: false,
                creation_date: None,
                ..OutputParams::default()
            },
        };
        let mut host = Files;
        let map = FontMap::new(b"cmr10 CMR10 <cmr10.pfb");
        let files = write_single_pages(
            &document,
            &[0, 1],
            "paper.pdf",
            map.clone(),
            PdfCache::default(),
            Some(&mut host),
        );
        assert_eq!(files.len(), 2);
        // A file is the same whether its parts come from the cache or not.
        let cache = PdfCache::default();
        for _ in 0..3 {
            let output = write_pdf(&document, map.clone(), cache.clone(), Some(&mut host));
            cache.end_round();
            let fresh = PdfCache::default();
            let expected = write_pdf(&document, map.clone(), fresh, Some(&mut host));
            assert!(output.data == expected.data);
        }
        for (index, data) in files.iter().enumerate() {
            let file = lopdf::Document::load_mem(data).unwrap();
            assert_eq!(file.get_pages().len(), 1);
            let text = file.extract_text(&[1]).unwrap();
            assert_eq!(text.trim(), ["A", "B"][index]);
        }
        let first = lopdf::Document::load_mem(&files[0]).unwrap();
        let link = first.get_object((link as u32, 0)).unwrap();
        let action = link.as_dict().unwrap().get(b"A").unwrap();
        let action = action.as_dict().unwrap();
        assert_eq!(action.get(b"S").unwrap().as_name().unwrap(), b"GoToR");
        let dest = action.get(b"D").unwrap().as_array().unwrap();
        assert_eq!(dest[0].as_i64().unwrap(), 1);
    }

    #[test]
    fn a_node_of_the_page_tree_has_at_most_six_children() {
        let mut state = PdfState::default();
        for _ in 0..40 {
            state.pages.push(Arc::default());
        }
        let document = Document {
            state: &state,
            fonts: &[],
            params: OutputParams {
                version: (1, 5),
                ..OutputParams::default()
            },
        };
        let output = write_pdf(&document, FontMap::new(b""), PdfCache::default(), None);
        let file = lopdf::Document::load_mem(&output.data).unwrap();
        assert_eq!(file.get_pages().len(), 40);
        let kids = file.objects.values().filter_map(|object| {
            let node = object.as_dict().ok()?;
            Some(node.get(b"Kids").ok()?.as_array().ok()?.len())
        });
        let mut kids: Vec<usize> = kids.collect();
        kids.sort_unstable();
        // Seven leaves, two nodes above them and the root.
        assert_eq!(kids, [1, 2, 4, 6, 6, 6, 6, 6, 6, 6]);
    }

    #[test]
    fn glyph_names_give_unicode_text() {
        let listed = BTreeMap::from([
            ("f_i".to_owned(), "0066 0069".to_owned()),
            ("alpha".to_owned(), "03B1".to_owned()),
        ]);
        let text = |name| glyph_unicode(name, &listed);
        assert_eq!(text("f_i").as_deref(), Some("fi"));
        assert_eq!(text("alpha.alt").as_deref(), Some("α"));
        assert_eq!(text("uni00410042").as_deref(), Some("AB"));
        assert_eq!(text("u1D400").as_deref(), Some("𝐀"));
        assert_eq!(text("nonsense"), None);
    }
}
