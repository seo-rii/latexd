//! `\special` in PDF pages of the XeTeX profile.
//!
//! XeTeX writes `\special` to its output for the driver that makes the PDF file. The
//! engine makes that file itself, so this module understands the commands of dvipdfmx.
//! They are executed when a page is shipped and give the same page model as the
//! commands of pdfTeX.

mod annotations;
mod color;
mod figures;
mod objects;
mod transform;
mod value;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::constants::*;
use crate::pdf::output::{OutputParams, bp, sp};
use crate::pdf::page::{Bytes, LiteralMode, PageOp};
use crate::pdf::writer::number;
use crate::pdfship::{DVI_ORIGIN, pdf_date};
use crate::pdfstate::{Matrix, PagePlace};
use crate::state::*;

pub use annotations::OpenArea;
pub use color::{Color, Paint};
pub use objects::Named;
use value::{Dict, Reader};

/// Why a command was not executed.
type Problem = Cow<'static, str>;
type SpecialResult<T> = Result<T, Problem>;
type Outcome = SpecialResult<()>;

/// Length of a `\special` in a message.
const SHOWN_SPECIAL: usize = 80;

/// The paper size of dvipdfmx in PDF units: A4.
const DEFAULT_PAPER: (f64, f64) = (595.28, 841.89);

/// What `\special` leaves behind for later pages.
#[derive(Debug, Clone, PartialEq)]
pub struct SpecialState {
    pub(crate) default_color: Color,
    /// Colors that `color push` and `pdf:bcolor` opened; they stay open on later pages.
    pub(crate) colors: Vec<Color>,
    pub(crate) background: Option<Paint>,
    /// The size that the last page had or that a command gave.
    pub(crate) page_size: Option<(Scaled, Scaled)>,
    /// `pdf:bop` and `pdf:eop`
    pub(crate) before_page: Vec<u8>,
    pub(crate) after_page: Vec<u8>,
    /// Objects by their names.
    pub(crate) names: Arc<BTreeMap<Bytes, Named>>,
    /// Resources of all following pages.
    resources: Dict,
    /// Entries of the root of the page tree.
    pages_attr: Dict,
    /// The array of two strings that `pdf:trailerid` gave.
    pub(crate) file_id: Option<Bytes>,
    /// A link that can go on in the next line or on the next page.
    pub(crate) link: Option<Box<OpenArea>>,
    /// Distance of link rectangles from their contents.
    link_margin: Scaled,
    /// Pictures from files.
    pictures: Arc<BTreeMap<figures::PictureKey, i32>>,
    /// Forms that were used before they were defined.
    used_early: Vec<i32>,
    /// Major and minor version of the PDF file.
    pub(crate) version: (u8, u8),
    /// Only used while a page is shipped.
    page: PageState,
}

impl Default for SpecialState {
    fn default() -> Self {
        Self {
            default_color: Color::default(),
            colors: Vec::new(),
            background: None,
            page_size: None,
            before_page: Vec::new(),
            after_page: Vec::new(),
            names: Arc::default(),
            resources: Dict::default(),
            pages_attr: Dict::default(),
            file_id: None,
            link: None,
            link_margin: 0,
            pictures: Arc::default(),
            used_early: Vec::new(),
            version: (1, 5),
            page: PageState::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
struct PageState {
    /// The origin of code that does not start at the current point.
    base: Point,
    /// What `q` in the page has saved.
    saved: Vec<Saved>,
    /// Entries of the page dictionary.
    attr: Dict,
    frame: Frame,
    /// Open `pdf:bxobj`, the innermost last.
    forms: Vec<figures::Capture>,
    /// Source position of the command, see [`crate::origin`].
    origin: u32,
}

/// What the page or a form in it has of its own.
#[derive(Debug, Clone, Default, PartialEq)]
struct Frame {
    resources: Dict,
    resources_object: Option<i32>,
}

type Point = (Scaled, Scaled);

#[derive(Debug, Clone, PartialEq)]
struct Saved {
    base: Point,
    matrix: Matrix,
}

impl SpecialState {
    pub(crate) fn color(&self) -> &Color {
        self.colors.last().unwrap_or(&self.default_color)
    }
}

/// Splits a command into the prefix that names its family and the rest.
fn split_prefix(data: &[u8]) -> (&'static str, &[u8]) {
    for prefix in ["pdf:", "x:", "dvipdfmx:"] {
        if let Some(rest) = data.strip_prefix(prefix.as_bytes()) {
            return (prefix, rest);
        }
    }
    ("", data)
}

impl Engine {
    /// Size of the next page and where its box begins. `\pdfpagewidth` and
    /// `\pdfpageheight` count if both are set.
    pub(crate) fn page_place_in_specials(&mut self) -> PagePlace {
        let size = (
            self.dimen_par(PDF_PAGE_WIDTH_CODE),
            self.dimen_par(PDF_PAGE_HEIGHT_CODE),
        );
        if size.0 != 0 && size.1 != 0 {
            self.pdf.special.page_size = Some(size);
        }
        let (width, height) = self.page_size_in_specials();
        PagePlace {
            left: self.h_offset().wrapping_add(DVI_ORIGIN),
            top: self.v_offset().wrapping_add(DVI_ORIGIN),
            width,
            height,
        }
    }

    pub(crate) fn output_params_of_specials(&self) -> OutputParams {
        OutputParams {
            compress_level: 9,
            object_streams: true,
            version: self.pdf.special.version,
            decimal_digits: 4,
            bitmap_resolution: 600,
            to_unicode: true,
            pages_attr: self.pdf.special.pages_attr.entries(),
            omit_info: false,
            creation_date: Some(pdf_date(self.config.epoch_seconds)),
            follow_references: true,
            ..OutputParams::default()
        }
    }

    pub(crate) fn begin_special_page(&mut self) {
        self.pdf.special.page = PageState {
            base: (DVI_ORIGIN, DVI_ORIGIN),
            frame: Frame {
                resources: self.pdf.special.resources.clone(),
                resources_object: None,
            },
            ..PageState::default()
        };
        if let Some(link) = &mut self.pdf.special.link {
            link.start_page();
        }
        if self.mag() != 1000 {
            let factor = f64::from(self.mag()) / 1000.0;
            let (h, v) = (self.ship.cur_h, self.ship.cur_v);
            (self.ship.cur_h, self.ship.cur_v) = self.pdf.special.page.base;
            self.transform([factor, 0.0, 0.0, factor, 0.0, 0.0]);
            (self.ship.cur_h, self.ship.cur_v) = (h, v);
        }
        if *self.pdf.special.color() != Color::default() {
            self.show_color();
        }
    }

    /// Closes what is open and adds what stands around the contents of the page.
    pub(crate) fn end_special_page(&mut self) {
        while !self.pdf.special.page.forms.is_empty() {
            self.special_warning("a form is open at the end of the page");
            let _ = self.finish_form(Dict::default());
        }
        self.collect_link_area();
        self.flush_link_area();
        let open = self.pdf.special.page.saved.len();
        if open > 0 {
            self.special_warning(&format!(
                "{open} saved graphics states are open at the end of the page"
            ));
            while self.restore_graphics().is_ok() {}
        }
        let (width, height) = self.page_size_in_specials();
        let mut page = std::mem::take(&mut self.pdf.page);
        (page.width, page.height) = (width, height);
        self.store_resources(&mut page);
        let attr = std::mem::take(&mut self.pdf.special.page.attr);
        if !attr.0.is_empty() {
            page.attr = Some(attr.entries().into());
        }
        let special = &self.pdf.special;
        let mut before = special.before_page.clone();
        let background = special.background.as_ref().and_then(|paint| {
            let size = (bp(width), bp(height));
            color::paint_page(paint, size.0, size.1)
        });
        if let Some(background) = background {
            before = [background, before].join(&b'\n');
        }
        let literal = |data: Vec<u8>| PageOp::Literal {
            mode: LiteralMode::Page,
            h: 0,
            v: 0,
            data: data.into(),
        };
        if !special.after_page.is_empty() {
            before.extend_from_slice(b"\nq");
            let after = [&b"Q\n"[..], &special.after_page].concat();
            page.ops.push(literal(after));
        }
        if !before.is_empty() {
            page.ops.insert(0, literal(before));
        }
        self.pdf.page = page;
        self.pdf.special.page = PageState::default();
    }

    /// The size of the page that is being shipped, which `\special` can change.
    pub(crate) fn page_size_in_specials(&mut self) -> (Scaled, Scaled) {
        let default = (sp(DEFAULT_PAPER.0), sp(DEFAULT_PAPER.1));
        *self.pdf.special.page_size.get_or_insert(default)
    }

    /// Executes a command and tells what is wrong with it.
    pub(crate) fn execute_special(&mut self, data: &[u8], origin: u32) {
        self.pdf.special.page.origin = origin;
        let mut data = data;
        while let Some((b' ', rest)) = data.split_first() {
            data = rest;
        }
        let (family, rest) = split_prefix(data);
        let mut reader = Reader::new(rest);
        let outcome = match family {
            "pdf:" => self.pdf_special(&mut reader),
            "x:" => self.x_special(&mut reader),
            "dvipdfmx:" => self.config_special(&mut reader),
            _ => self.other_special(&mut reader),
        };
        if let Err(problem) = outcome {
            let shown = String::from_utf8_lossy(&data[..data.len().min(SHOWN_SPECIAL)]);
            let dots = if data.len() > SHOWN_SPECIAL {
                "..."
            } else {
                ""
            };
            self.special_warning(&format!("\\special{{{shown}{dots}}}: {problem}"));
        }
    }

    fn special_warning(&mut self, message: &str) {
        self.print_nl("xdvipdfmx:warning: ");
        self.print_s(message);
        self.print_ln();
    }

    fn pdf_special(&mut self, reader: &mut Reader) -> Outcome {
        let command = reader.identifier().unwrap_or_default();
        match command {
            "literal" => {
                if reader.accept("direct") {
                    self.code_at_base(reader.rest());
                } else if reader.accept("reverse") {
                    return Err("text that runs to the left is not supported".into());
                } else {
                    self.code_here(reader.rest());
                }
            }
            "code" => self.code_at_base(reader.rest()),
            "content" => {
                self.save_graphics();
                self.code_here(reader.rest());
                self.restore_graphics()?;
            }
            "bcontent" => {
                self.save_graphics();
                self.pdf.special.page.base = self.current_point();
            }
            "btrans" | "begintransform" | "begintrans" | "bt" => {
                let matrix = transform::Placement::read(reader)?.matrix();
                self.save_graphics();
                self.transform(matrix);
            }
            "econtent" | "etrans" | "endtransform" | "endtrans" | "et" => {
                self.restore_graphics()?;
                self.show_color();
            }
            "bcolor" | "bc" | "begincolor" => self.begin_color(reader, false)?,
            "setcolor" | "sc" => self.begin_color(reader, true)?,
            "ecolor" | "ec" | "endcolor" => self.end_color()?,
            "bgcolor" | "bgc" | "bbc" | "bbg" => self.background_special(reader, true)?,
            "ann" | "annot" | "annotation" => self.annotation_special(reader)?,
            "bann" | "beginann" | "bannot" => self.begin_link(reader)?,
            "eann" | "endann" | "eannot" => self.end_link_area()?,
            "nolink" => self.pause_link(true),
            "link" => self.pause_link(false),
            // This one makes an object that nothing refers to.
            "xann" | "xannot" => {}
            "dest" => self.dest_special(reader)?,
            "out" | "outline" => self.outline_special(reader)?,
            "article" | "art" => self.article_special(reader)?,
            "bead" | "thread" => self.bead_special(reader)?,
            "bxobj" | "beginxobj" => self.begin_form(reader)?,
            "exobj" | "endxobj" => self.end_form(reader)?,
            "uxobj" | "usexobj" => self.use_form(reader)?,
            "image" | "img" | "epdf" => self.image_special(reader)?,
            "obj" | "object" => self.object_special(reader)?,
            "put" => self.put_special(reader)?,
            "close" => self.close_special(reader)?,
            "stream" => self.stream_special(reader, false)?,
            "fstream" => self.stream_special(reader, true)?,
            "docinfo" => self.docinfo_special(reader)?,
            "docview" => self.docview_special(reader)?,
            "names" => self.names_special(reader)?,
            "pageresources" => self.page_resources_special(reader)?,
            "trailerid" => self.trailer_id_special(reader)?,
            "mapline" => self.map_special(reader, false)?,
            "mapfile" => self.map_special(reader, true)?,
            // Texts are UTF-8 and are converted without a table.
            "tounicode" => {}
            "encrypt" => return Err("encryption is not supported".into()),
            "minorversion" => self.pdf.special.version.1 = Self::version_number(reader)?,
            "majorversion" => self.pdf.special.version.0 = Self::version_number(reader)?.max(1),
            "bop" => self.pdf.special.before_page = reader.rest().trim_ascii().to_vec(),
            "eop" => self.pdf.special.after_page = reader.rest().trim_ascii().to_vec(),
            _ => return Err("this command is not known".into()),
        }
        Ok(())
    }

    fn version_number(reader: &mut Reader) -> SpecialResult<u8> {
        match reader.number() {
            Some(number @ 0.0..=9.0) => Ok(number as u8),
            _ => Err("the number of the version is wrong".into()),
        }
    }

    fn x_special(&mut self, reader: &mut Reader) -> Outcome {
        match reader.identifier().unwrap_or_default() {
            "gsave" => self.save_graphics(),
            "grestore" => {
                self.restore_graphics()?;
                self.show_color();
            }
            "scale" => {
                let [x, y] = reader.numbers().ok_or("two numbers are missing")?;
                self.transform([x, 0.0, 0.0, y, 0.0, 0.0]);
            }
            "rotate" => {
                let [angle] = reader.numbers().ok_or("a number is missing")?;
                self.transform(transform::rotation(angle));
            }
            "fontmapline" => self.map_special(reader, false)?,
            "fontmapfile" => self.map_special(reader, true)?,
            "backgroundcolor" => self.background_special(reader, false)?,
            // The mode of the text operators, the width of their lines and more code.
            "renderingmode" => {
                let [mode] = reader.numbers().ok_or("a number is missing")?;
                let mut code = format!("{} Tr", number(mode, 0)).into_bytes();
                if let Some(width) = reader.number() {
                    code.extend_from_slice(format!(" {} w", number(width, 5)).as_bytes());
                }
                code.push(b' ');
                code.extend_from_slice(reader.rest());
                self.place_direct(&code);
            }
            "textcolor" | "textcoloroff" | "outline" | "outlineoff" | "shadow" | "shadowoff"
            | "colorshadow" | "initoverlay" | "clipoverlay" => {
                return Err("this command is not supported".into());
            }
            _ => return Err("this command is not known".into()),
        }
        Ok(())
    }

    fn other_special(&mut self, reader: &mut Reader) -> Outcome {
        let whole = *reader;
        match reader.identifier().unwrap_or_default() {
            "color" => self.color_special(reader),
            "background" => self.background_special(reader, false),
            "papersize" if reader.accept("=") => self.paper_size(reader),
            "landscape" => {
                let (width, height) = self.page_size_in_specials();
                self.set_page_size(height, width);
                Ok(())
            }
            _ => {
                *reader = whole;
                Err("this command is not known".into())
            }
        }
    }

    /// `dvipdfmx:config g 3bp`: a command line option.
    fn config_special(&mut self, reader: &mut Reader) -> Outcome {
        if !reader.accept("config") {
            return Err("this command is not known".into());
        }
        if reader.accept("g ") {
            let margin = reader.length().ok_or("the margin is missing")?;
            self.pdf.special.link_margin = sp(margin);
        }
        Ok(())
    }

    /// `papersize=width,height`
    fn paper_size(&mut self, reader: &mut Reader) -> Outcome {
        let width = reader.length().ok_or("the paper size has no width")?;
        reader.accept(",");
        let height = reader.length().ok_or("the paper size has no height")?;
        self.set_page_size(sp(width), sp(height));
        Ok(())
    }

    fn set_page_size(&mut self, width: Scaled, height: Scaled) {
        self.pdf.special.page_size = Some((width, height));
        (self.pdf.page.width, self.pdf.page.height) = (width, height);
    }

    // --- code in the page ----------------------------------------------------------

    fn current_point(&self) -> Point {
        (self.ship.cur_h, self.ship.cur_v)
    }

    /// Code that starts at the current point.
    fn code_here(&mut self, code: &[u8]) {
        let (h, v) = self.current_point();
        self.place_code(h, v, code);
    }

    /// Code in the coordinates of the page, whose origin is 1 inch from the left and
    /// upper edge.
    fn code_at_base(&mut self, code: &[u8]) {
        let (h, v) = self.pdf.special.page.base;
        self.place_code(h, v, code);
    }

    fn place_code(&mut self, h: Scaled, v: Scaled, code: &[u8]) {
        let code = code.trim_ascii();
        if code.is_empty() {
            return;
        }
        self.pdf.page.ops.push(PageOp::Literal {
            mode: LiteralMode::SetOrigin,
            h,
            v,
            data: code.into(),
        });
    }

    /// Code that may stand in the middle of a text.
    fn place_direct(&mut self, code: &[u8]) {
        self.place_literal(LiteralMode::Direct, code.trim_ascii().into());
    }

    fn save_graphics(&mut self) {
        let base = self.pdf.special.page.base;
        let matrix = self.pdf.matrix;
        self.pdf.special.page.saved.push(Saved { base, matrix });
        self.pdf.page.ops.push(PageOp::Save {
            h: base.0,
            v: base.1,
        });
    }

    fn restore_graphics(&mut self) -> Outcome {
        let saved = self.pdf.special.page.saved.pop();
        let saved = saved.ok_or("there is no saved graphics state")?;
        self.collect_link_area();
        let (h, v) = self.pdf.special.page.base;
        self.pdf.page.ops.push(PageOp::Restore { h, v });
        self.pdf.matrix = saved.matrix;
        self.pdf.special.page.base = saved.base;
        Ok(())
    }

    /// Applies a matrix with its origin at the current point.
    fn transform(&mut self, matrix: Matrix) {
        self.collect_link_area();
        self.code_here(transform::operator(matrix).as_bytes());
        self.concat_matrix(matrix);
    }
}

#[cfg(test)]
mod tests;
