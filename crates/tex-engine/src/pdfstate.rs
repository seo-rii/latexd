//! State of the e-TeX and pdfTeX extensions.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use crate::chunked::Chunked;
use crate::pdf::image::ImageInfo;
use crate::pdf::page::{Bytes, DestId, DestKind, LiteralMode, Page, PageRect};
use crate::special::SpecialState;
use crate::state::Ptr;

/// What a link or an outline entry does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// `user`: the raw contents of the annotation.
    User(Bytes),
    Goto {
        file: Option<Bytes>,
        target: Target,
        new_window: Option<bool>,
    },
    Thread {
        file: Option<Bytes>,
        id: DestId,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Dest(DestId),
    /// Page number and the rest of the destination array.
    Page(i32, Bytes),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackAction {
    Set,
    Push,
    Pop,
    Current,
}

/// Contents of a whatsit node. The node holds the index in `PdfState::specs`,
/// so copies of a node share it.
#[derive(Debug, Clone, PartialEq)]
pub enum Spec {
    /// A XeTeX picture takes space in the list and emits a special at shipout.
    #[cfg(feature = "opentype")]
    Picture {
        path: Arc<str>,
        special: Bytes,
    },
    Literal {
        mode: LiteralMode,
        data: Bytes,
    },
    /// `\pdfliteral shipout`: a token list that is expanded when it is shipped.
    LateLiteral {
        mode: LiteralMode,
        tokens: Ptr,
    },
    ColorStack {
        stack: usize,
        action: StackAction,
        data: Bytes,
    },
    SetMatrix(Bytes),
    Annotation {
        object: i32,
        data: Bytes,
    },
    Link {
        /// 0 until the document asks for it.
        object: i32,
        attr: Option<Bytes>,
        action: Arc<Action>,
    },
    Dest {
        id: DestId,
        kind: DestKind,
    },
    /// `\pdfrefobj`, `\pdfrefxform` and `\pdfrefximage`.
    Object(i32),
    /// One article bead or the start of a running thread.
    Thread {
        attr: Option<Bytes>,
        id: DestId,
    },
    /// The glue of `\pdfsnapy`: width, and stretch and shrink with their orders.
    SnapY(i32, [(i32, i32); 2]),
    SnapYComp(i32),
}

/// A numbered PDF object that the document can refer to.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Object {
    /// Only the number is taken.
    #[default]
    Reserved,
    Raw(Arc<RawObject>),
    Form(Arc<Form>),
    Image(Arc<Image>),
    Outline(Arc<Outline>),
    /// The number of the page, from 1.
    Page(i32),
    /// The dictionary of the engine font with this number.
    Font(i32),
    /// What the file itself needs, for `\special`.
    Part(FilePart),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePart {
    Catalog,
    /// The root of the page tree.
    Pages,
    Names,
    Info,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawObject {
    /// `Some` for a stream, with its extra dictionary entries.
    pub stream: Option<Bytes>,
    pub data: Bytes,
    /// The name of the file that `data` comes from.
    pub file: Option<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// Number in the resource name `/Fm...`.
    pub name: i32,
    pub attr: Option<Bytes>,
    pub resources: Option<Bytes>,
    /// The box, until the form is used for the first time.
    pub list: Ptr,
    pub width: i32,
    pub height: i32,
    pub depth: i32,
    /// The reference point from the lower left corner (`\special`).
    pub origin: (i32, i32),
    /// Pages give the place of the reference point and not that of the lower left
    /// corner, because the form was used before its definition.
    pub placed_by_origin: bool,
    pub contents: Option<Arc<Page>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    /// Number in the resource name `/Im...`.
    pub name: i32,
    pub info: Arc<ImageInfo>,
    pub attr: Option<Bytes>,
    pub color_space: Option<i32>,
    /// `\pdfgamma` and `\pdfimagegamma` when the image was first used, if they matter.
    pub gamma: Option<(i32, i32)>,
    pub width: i32,
    pub height: i32,
    pub depth: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    pub attr: Option<Bytes>,
    pub action: Arc<Action>,
    pub count: i32,
    pub title: Bytes,
    /// The depth in the tree, for `\special`. Then the sign of `count` tells whether the
    /// entry is open, and entries can follow on any level.
    pub level: Option<i32>,
}

/// A stack of graphics states (`\pdfcolorstackinit`).
#[derive(Debug, Clone, PartialEq)]
pub struct ColorStack {
    pub mode: LiteralMode,
    /// Restore the current value at the start of each page.
    pub per_page: bool,
    pub initial: Bytes,
    pub current: Bytes,
    pub saved: Vec<Bytes>,
}

/// An open `\pdfstartlink`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpenLink {
    pub spec: usize,
    pub size: RuleSize,
    /// Nesting depth of the box that contains the start.
    pub level: i32,
    /// Index of its last rectangle on the current page.
    pub part: Option<usize>,
    /// That rectangle before `\pdfsetmatrix` was applied.
    pub raw: PageRect,
    /// True when the link has a rectangle on this or an earlier page.
    pub started: bool,
}

/// `[a, b, c, d, e, f]` as in PDF, but with `y` pointing downwards.
pub type Matrix = [f64; 6];

pub const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Where the material of a page goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PagePlace {
    /// Added to the coordinates of the walk to get those on the page.
    pub left: i32,
    pub top: i32,
    /// Size of the page.
    pub width: i32,
    pub height: i32,
}

/// Dimensions of a rule; `NULL_FLAG` stands for "as large as the box".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleSize {
    pub width: i32,
    pub height: i32,
    pub depth: i32,
}

/// A running article belongs to one page. Forms cannot contain threads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ThreadState {
    #[default]
    Closed,
    Form,
    Open {
        level: i32,
        size: RuleSize,
        /// Index of the start bead on the current page.
        start: usize,
    },
}

/// Parameters that may not change after the first bytes of a PDF file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileSetup {
    pub major_version: i32,
    pub minor_version: i32,
    pub draft_mode: i32,
}

/// State of the PDF timer, independent of the document date.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PdfTimer {
    next: u32,
    reset_at: u64,
    /// A reset or read must be visible to tail comparison even if the timer
    /// later has exactly the same value.
    accesses: u64,
    pub external: bool,
}

impl PdfTimer {
    pub fn reset(&mut self, now: Option<u64>) {
        self.accesses = self.accesses.wrapping_add(1);
        self.external |= now.is_some();
        self.next = 0;
        self.reset_at = now.unwrap_or(0);
    }

    pub fn read(&mut self, now: Option<u64>, step: u32) -> i32 {
        self.accesses = self.accesses.wrapping_add(1);
        let value = if let Some(ticks) = now {
            self.external = true;
            ticks.saturating_sub(self.reset_at)
        } else {
            let elapsed = self.next;
            self.next = self.next.saturating_add(step);
            u64::from(elapsed)
        };
        i32::try_from(value).unwrap_or(i32::MAX)
    }
}

/// Variables that only the extensions use.
#[derive(Debug, Clone)]
pub struct PdfState {
    pub specs: Chunked<Spec>,
    /// Object `n` is at index `n - 1`.
    pub objects: Chunked<Object>,
    pub pages: Chunked<Arc<Page>>,
    /// Object numbers of pages, also of pages that do not exist yet.
    pub page_objects: BTreeMap<i32, i32>,
    /// Identifiers of all destinations so far.
    pub dests: Arc<HashSet<DestId>>,
    /// Raw objects that must be written.
    pub referenced: Arc<BTreeSet<i32>>,
    /// Images and raw objects that an earlier page or `\immediate` has put into the
    /// file.
    pub written: Arc<BTreeSet<i32>>,
    pub color_stacks: Vec<ColorStack>,
    pub outlines: Chunked<i32>,
    pub form_count: i32,
    pub image_count: i32,
    /// Files that were read already, by name, page and page box.
    pub images: BTreeMap<(String, i32, i32), Arc<ImageInfo>>,

    pub last_obj: i32,
    pub last_xform: i32,
    pub last_ximage: i32,
    pub last_ximage_pages: i32,
    pub last_ximage_colordepth: i32,
    pub last_annot: i32,
    /// Index of the last link in `specs`.
    pub last_link: Option<usize>,
    /// The document has asked for the number of a link. Since then each new link takes
    /// one. Without this, the numbers of all other objects would depend on the links.
    pub numbers_links: bool,
    pub last_x_pos: i32,
    pub last_y_pos: i32,
    /// The last `\pdfsnaprefpoint`, measured down from the top. It survives shipout.
    pub snap_ref_v: i32,
    pub retval: i32,

    /// The value of `\pdfoutput` at the first page, which then holds for all.
    pub fixed_output: Option<bool>,
    /// Parameters that the start of the PDF file fixed.
    pub file_setup: Option<FileSetup>,
    /// The page or form that is being shipped, if the output is not DVI.
    pub page: Page,
    pub shipping: bool,
    pub place: PagePlace,
    pub matrix: Matrix,
    pub saved_matrices: Vec<Matrix>,
    /// Forms that the page needs and that were not shipped yet.
    pub waiting_forms: Vec<i32>,
    pub open_links: Vec<OpenLink>,
    pub(crate) thread: ThreadState,
    pub running_links: bool,

    pub info: Vec<u8>,
    pub catalog: Vec<u8>,
    pub open_action: Option<Arc<Action>>,
    pub names: Vec<u8>,
    pub trailer: Vec<u8>,
    pub trailer_id: Option<Bytes>,

    /// Map items for the DVI driver, in order: mode character, file or line.
    pub map_changes: Vec<(bool, char, String)>,
    /// Changes made by `\pdfmapfile` or `\pdfmapline` are not part of a format.
    pub(crate) job_map: Option<Arc<crate::pdf::fontmap::JobMap>>,
    pub glyph_to_unicode: Arc<BTreeMap<String, String>>,
    pub font_objects: BTreeMap<i32, i32>,
    pub font_attrs: BTreeMap<i32, Bytes>,
    pub included_chars: BTreeMap<i32, BTreeSet<u8>>,
    /// Fonts with `\pdfnobuiltintounicode`.
    pub no_unicode_fonts: BTreeSet<i32>,

    /// Subject of the last `\pdfmatch` and the byte ranges it found.
    pub match_subject: Bytes,
    pub match_ranges: Vec<Option<(usize, usize)>>,
    pub random: crate::random::Random,
    pub(crate) timer: PdfTimer,
    /// Name of the font that `\pdfspacefont` chose, empty for the usual one.
    pub space_font: Bytes,
    /// The space font is fixed when the first space needs it.
    pub space_font_number: Option<i32>,
    pub interword_spaces: bool,
    pub special: SpecialState,
}

impl Default for PdfState {
    fn default() -> Self {
        let black: Bytes = Arc::from(*b"0 g 0 G");
        Self {
            specs: Chunked::default(),
            objects: Chunked::default(),
            pages: Chunked::default(),
            page_objects: BTreeMap::new(),
            dests: Arc::default(),
            written: Arc::default(),
            referenced: Arc::default(),
            color_stacks: vec![ColorStack {
                mode: LiteralMode::Direct,
                per_page: true,
                initial: black.clone(),
                current: black,
                saved: Vec::new(),
            }],
            outlines: Chunked::default(),
            form_count: 0,
            image_count: 0,
            images: BTreeMap::new(),
            last_obj: 0,
            last_xform: 0,
            last_ximage: 0,
            last_ximage_pages: 0,
            last_ximage_colordepth: 0,
            last_annot: 0,
            last_link: None,
            numbers_links: false,
            last_x_pos: 0,
            last_y_pos: 0,
            snap_ref_v: 0,
            retval: 0,
            fixed_output: None,
            file_setup: None,
            page: Page::default(),
            shipping: false,
            place: PagePlace::default(),
            matrix: IDENTITY,
            saved_matrices: Vec::new(),
            waiting_forms: Vec::new(),
            open_links: Vec::new(),
            thread: ThreadState::Closed,
            running_links: true,
            info: Vec::new(),
            catalog: Vec::new(),
            open_action: None,
            names: Vec::new(),
            trailer: Vec::new(),
            trailer_id: None,
            map_changes: Vec::new(),
            job_map: None,
            glyph_to_unicode: Arc::default(),
            font_objects: BTreeMap::new(),
            font_attrs: BTreeMap::new(),
            included_chars: BTreeMap::new(),
            no_unicode_fonts: BTreeSet::new(),
            match_subject: Arc::from([]),
            match_ranges: Vec::new(),
            random: crate::random::Random::default(),
            timer: PdfTimer::default(),
            space_font: Arc::from([]),
            space_font_number: None,
            interword_spaces: false,
            special: SpecialState::default(),
        }
    }
}

impl PdfState {
    /// Takes the next object number.
    pub fn new_object(&mut self, object: Object) -> i32 {
        self.objects.push(object) as i32 + 1
    }

    pub fn object(&self, number: i32) -> Option<&Object> {
        self.objects
            .get(usize::try_from(number).ok()?.checked_sub(1)?)
    }

    pub fn object_mut(&mut self, number: i32) -> Option<&mut Object> {
        self.objects
            .get_mut(usize::try_from(number).ok()?.checked_sub(1)?)
    }

    /// `\pdflastlink`
    pub fn last_link_object(&mut self) -> i32 {
        self.numbers_links = true;
        let Some(index) = self.last_link else {
            return 0;
        };
        let Some(Spec::Link { object, action, .. }) = self.specs.get(index) else {
            return 0;
        };
        if *object != 0 {
            return *object;
        }
        let action = action.clone();
        let number = self.new_object(Object::Reserved);
        if let Some(Spec::Link { object, .. }) = self.specs.get_mut(index) {
            *object = number;
        }
        // It may be on a page already.
        let place = |page: &Page| {
            page.annotations.iter().position(|annotation| {
                matches!(&annotation.spec, Spec::Link { action: other, .. } if Arc::ptr_eq(other, &action))
            })
        };
        for page in 0..self.pages.len() {
            if let Some(at) = self.pages.get(page).and_then(|page| place(page)) {
                if let Some(page) = self.pages.get_mut(page) {
                    Arc::make_mut(page).annotations[at].object = number;
                }
                return number;
            }
        }
        if let Some(at) = place(&self.page) {
            self.page.annotations[at].object = number;
        }
        number
    }

    /// The object of a page; it can be requested before the page exists.
    pub fn page_object(&mut self, page: i32) -> i32 {
        if let Some(&object) = self.page_objects.get(&page) {
            return object;
        }
        let object = self.new_object(Object::Page(page));
        self.page_objects.insert(page, object);
        object
    }

    pub fn font_object(&mut self, font: i32) -> i32 {
        if let Some(&object) = self.font_objects.get(&font) {
            return object;
        }
        let object = self.new_object(Object::Font(font));
        self.font_objects.insert(font, object);
        object
    }

    /// Marks an object for output, with everything that depends on it.
    pub fn refer(&mut self, number: i32) {
        if !self.referenced.contains(&number) {
            Arc::make_mut(&mut self.referenced).insert(number);
        }
    }
}
