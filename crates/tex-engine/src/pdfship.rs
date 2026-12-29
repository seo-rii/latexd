//! Shipping a box as a [`Page`] instead of a DVI page.
//!
//! `hlist_out` and `vlist_out` in `ship.rs` walk the box for both kinds of
//! output. The procedures here receive what they find.

use std::sync::Arc;

use crate::constants::*;
use crate::extcodes::*;
use crate::host::FileKind;
use crate::micro::per_mille;
use crate::pdf::fontmap::{FontMap, JobMap};
use crate::pdf::identity::PageDigests;
use crate::pdf::image::{GroupKind, ImageInfo, ImageKind};
use crate::pdf::output::{
    Document, EngineFont, OutputParams, SP_PER_BP, try_write_single_pages, write_pdf,
};
use crate::pdf::page::{
    Bytes, DestId, DestKind, LiteralMode, Page, PageOp, PageRect, PlacedAnnotation, PlacedBead,
    PlacedDest,
};
use crate::pdf::writer::ObjectCounts;
use crate::pdfstate::*;
use crate::state::*;
use crate::strings::EMPTY_STRING;

/// 1 inch, the origin of DVI pages.
pub(crate) const DVI_ORIGIN: Scaled = 4_736_286;

/// Length of a `\special` in the message that it is ignored.
const SHOWN_SPECIAL: usize = 65;

const WRONG_LEVEL: &str = "\\pdfendlink ended up in different nesting level than \\pdfstartlink";

/// The box that contains a whatsit node, and where it is on the page.
#[derive(Clone, Copy)]
pub(crate) struct OuterBox {
    pub node: Ptr,
    pub left_edge: Scaled,
    pub base_line: Scaled,
}

impl Engine {
    /// True if pages are PDF as xdvipdfmx writes it.
    pub(crate) fn follows_dvipdfmx(&self) -> bool {
        self.config.program == Program::XeTex || self.config.dvipdfmx
    }

    /// `\pdfoutput` at the first page decides for the whole job.
    pub(crate) fn output_is_pdf(&mut self) -> R<bool> {
        if self.follows_dvipdfmx() {
            let wanted = !self.config.xdv;
            return Ok(*self.pdf.fixed_output.get_or_insert(wanted));
        }
        let wanted = self.config.extended && self.pdf_output() > 0;
        let fixed = *self.pdf.fixed_output.get_or_insert(wanted);
        if fixed != wanted {
            self.pdf_error(
                "setup",
                "\\pdfoutput can only be changed before anything is written to the output",
            )?;
            let value = i32::from(fixed);
            self.geq_word_define(INT_BASE + PDF_OUTPUT_CODE, value);
        }
        Ok(fixed)
    }

    /// Size of the page for the box `p` and the position of its upper left corner.
    fn page_geometry(&self, p: Ptr) -> PagePlace {
        let (x, y) = if self.pdf.fixed_output == Some(true) {
            (
                self.dimen_par(PDF_H_ORIGIN_CODE),
                self.dimen_par(PDF_V_ORIGIN_CODE),
            )
        } else {
            (DVI_ORIGIN, DVI_ORIGIN)
        };
        let left = self.h_offset().wrapping_add(x);
        let top = self.v_offset().wrapping_add(y);
        let or = |given: Scaled, size: Scaled, margin: Scaled| {
            if given == 0 {
                size.wrapping_add(margin.wrapping_mul(2))
            } else {
                given
            }
        };
        PagePlace {
            left,
            top,
            width: or(self.dimen_par(PDF_PAGE_WIDTH_CODE), self.width(p), left),
            height: or(
                self.dimen_par(PDF_PAGE_HEIGHT_CODE),
                self.height(p).wrapping_add(self.depth(p)),
                top,
            ),
        }
    }

    /// `\pdfsavepos` works for DVI pages too.
    fn save_position(&mut self) {
        let place = self.pdf.place;
        self.pdf.last_x_pos = self.ship.cur_h.wrapping_add(place.left);
        self.pdf.last_y_pos = place
            .height
            .wrapping_sub(self.ship.cur_v.wrapping_add(place.top));
    }

    pub(crate) fn begin_dvi_page(&mut self, p: Ptr) {
        self.pdf.place = self.page_geometry(p);
        self.pdf.place.left -= self.h_offset();
        self.pdf.place.top -= self.v_offset();
    }

    /// Ships the box `p` as a page.
    pub(crate) fn ship_page(&mut self, p: Ptr) -> R {
        if self.output_file_name == 0 {
            if self.job_name == 0 {
                self.open_log_file()?;
            }
            self.pack_job_name(".pdf");
            let name = self.name_of_file.clone();
            self.output_file_name = self.new_string(&name);
        }
        let (place, mag) = if self.follows_dvipdfmx() {
            (self.page_place_in_specials(), None)
        } else {
            self.prepare_mag()?;
            let mag = self.mag();
            (self.page_geometry(p), (mag != 1000).then_some(mag))
        };
        let attr = self.token_register_bytes(PDF_PAGE_ATTR_LOC);
        let resources = self.token_register_bytes(PDF_PAGE_RESOURCES_LOC);
        self.pdf.page = Page {
            width: place.width,
            height: place.height,
            mag,
            counts: std::array::from_fn(|k| self.count(k as i32)),
            attr,
            resources,
            ..Page::default()
        };
        self.ship.cur_h = place.left;
        self.ship.cur_v = self.height(p).wrapping_add(place.top);
        #[cfg(feature = "opentype")]
        if self.unicode {
            self.ship.dvi_h = DVI_ORIGIN;
            self.ship.dvi_v = DVI_ORIGIN;
        }
        // The coordinates are those of the page already.
        self.pdf.place = PagePlace {
            left: 0,
            top: 0,
            ..place
        };
        for k in 0..self.pdf.color_stacks.len() {
            let stack = &self.pdf.color_stacks[k];
            if !stack.per_page || stack.current.is_empty() || &*stack.current == b"0 g 0 G" {
                continue;
            }
            let (mode, data) = (stack.mode, stack.current.clone());
            self.place_literal(mode, data);
        }
        for link in &mut self.pdf.open_links {
            link.part = None;
        }
        self.pdf.matrix = IDENTITY;
        self.pdf.saved_matrices.clear();
        self.pdf.shipping = true;
        if self.follows_dvipdfmx() {
            self.begin_special_page();
        }
        let result = self.page_out(p);
        self.pdf.thread = ThreadState::Closed;
        self.pdf.shipping = false;
        result?;
        if self.follows_dvipdfmx() {
            self.end_special_page();
        }
        let mut page = std::mem::take(&mut self.pdf.page);
        if !self.follows_dvipdfmx() {
            page.group = self.write_used(&page);
        }
        self.ship.total_pages += 1;
        self.ship.cur_s = -1;
        let number = self.ship.total_pages;
        self.pdf.page_object(number);
        self.pdf.pages.push(Arc::new(page));
        if self.config.stop_after_pages {
            self.stop_requested = true;
        }

        let mut next = 0;
        while let Some(&object) = self.pdf.waiting_forms.get(next) {
            next += 1;
            self.ship_form(object)?;
        }
        self.pdf.waiting_forms.clear();
        Ok(())
    }

    /// Lays out the box of a form object, unless that has been done already.
    pub(crate) fn ship_form(&mut self, object: i32) -> R {
        let Some(Object::Form(form)) = self.pdf.object_mut(object) else {
            return Ok(());
        };
        let form = Arc::make_mut(form);
        let list = std::mem::replace(&mut form.list, NULL);
        if list == NULL {
            return Ok(());
        }
        let (width, depth, total) = (form.width, form.depth, form.height.wrapping_add(form.depth));
        let outer_place = std::mem::replace(
            &mut self.pdf.place,
            PagePlace {
                left: 0,
                top: 0,
                width,
                height: total,
            },
        );
        let outer_page = std::mem::replace(
            &mut self.pdf.page,
            Page {
                width,
                height: total,
                ..Page::default()
            },
        );
        let outer_links = std::mem::take(&mut self.pdf.open_links);
        let outer_thread = std::mem::replace(&mut self.pdf.thread, ThreadState::Form);
        let outer_matrix = std::mem::replace(&mut self.pdf.matrix, IDENTITY);
        let outer_matrices = std::mem::take(&mut self.pdf.saved_matrices);
        let outer_shipping = std::mem::replace(&mut self.pdf.shipping, true);
        let outer_ship = (self.ship.cur_h, self.ship.cur_v, self.ship.cur_s);
        // Each form starts with the initial graphics state.
        let mut outer_colors = Vec::new();
        for stack in &mut self.pdf.color_stacks {
            let current = std::mem::replace(&mut stack.current, stack.initial.clone());
            outer_colors.push((current, std::mem::take(&mut stack.saved)));
        }

        self.ship.cur_h = 0;
        self.ship.cur_v = total.wrapping_sub(depth);
        self.ship.cur_s = -1;
        let result = self.page_out(list);

        let contents = std::mem::replace(&mut self.pdf.page, outer_page);
        self.pdf.place = outer_place;
        self.pdf.open_links = outer_links;
        self.pdf.thread = outer_thread;
        self.pdf.matrix = outer_matrix;
        self.pdf.saved_matrices = outer_matrices;
        self.pdf.shipping = outer_shipping;
        (self.ship.cur_h, self.ship.cur_v, self.ship.cur_s) = outer_ship;
        for (stack, (current, saved)) in self.pdf.color_stacks.iter_mut().zip(outer_colors) {
            stack.current = current;
            stack.saved = saved;
        }
        result?;
        self.write_used(&contents);
        if let Some(Object::Form(form)) = self.pdf.object_mut(object) {
            Arc::make_mut(form).contents = Some(Arc::new(contents));
        }
        self.flush_node_list(list);
        Ok(())
    }

    /// Reports the files that `page` is the first to use, as they are written after
    /// it, and gives the image that determines the transparency group of the page.
    fn write_used(&mut self, page: &Page) -> Option<i32> {
        for &object in &page.objects {
            self.write_raw(object);
        }
        let (mut group, mut pages_with_group) = (None, 0);
        for op in &page.ops {
            let PageOp::Object { object, .. } = *op else {
                continue;
            };
            if let Some(Object::Image(image)) = self.pdf.object(object) {
                let info = image.info.clone();
                if self.write_image(object, &info, pages_with_group > 0)
                    && let Some(kind) = info.group
                {
                    group = group.or(Some(object));
                    pages_with_group += i32::from(kind == GroupKind::Page);
                }
            }
        }
        group
    }

    /// Reports the file of a raw object that is written now.
    pub(crate) fn write_raw(&mut self, object: i32) {
        if let Some(Object::Raw(raw)) = self.pdf.object(object)
            && let Some(name) = raw.file.clone()
            && Arc::make_mut(&mut self.pdf.written).insert(object)
        {
            self.print_s(&format!("<<{name}>>"));
        }
    }

    /// Reports that an image is written now, unless that has happened before.
    /// `has_group`: the page already has the group of another included page.
    pub(crate) fn write_image(&mut self, object: i32, info: &ImageInfo, has_group: bool) -> bool {
        if !Arc::make_mut(&mut self.pdf.written).insert(object) {
            return false;
        }
        self.print_s(" <");
        self.print_s(&info.path);
        if !self.follows_dvipdfmx() && self.pdf.job_map.is_none() && info.has_page_fonts() {
            self.pdf_map(false);
        }
        // Samples of 16 bits need PDF 1.5.
        let deep = info.kind == ImageKind::Png && info.color_depth > 8;
        let version = (self.pdf_major_version(), self.pdf_minor_version());
        let corrected = info.kind == ImageKind::Png && self.pdf_image_apply_gamma() != 0;
        if corrected {
            let gamma = (self.pdf_gamma(), self.pdf_image_gamma());
            if let Some(Object::Image(image)) = self.pdf.object_mut(object) {
                Arc::make_mut(image).gamma = Some(gamma);
            }
        }
        if info.copied && !corrected && !(deep && version < (1, 5)) {
            self.print_s(" (PNG copy)");
        }
        if info.rotate != 0 {
            self.print_s(&format!(", page is rotated {} degrees", info.rotate));
        }
        if has_group
            && info.group == Some(GroupKind::Page)
            && self.pdf_suppress_warning_page_group() <= 0
        {
            self.warn_about_file(
                info,
                "multiple pdfs with page group included in a single page",
            );
        }
        for (key, kind) in info.odd_resources() {
            self.warn_about_file(
                info,
                &format!(
                    "invalid other resource which is no dict (key '{key}', type <{kind}>); ignored."
                ),
            );
        }
        self.print_s(">");
        true
    }

    fn warn_about_file(&mut self, info: &ImageInfo, message: &str) {
        let message = format!("(file {}): PDF inclusion: {message}", info.path);
        self.program_warning(&message, " ");
    }

    /// `pdfTeX warning: pdflatex: ...` after an empty line. `mark` stands between the
    /// name of the program and the message.
    pub(crate) fn program_warning(&mut self, message: &str, mark: &str) {
        self.print_ln();
        self.print_ln();
        self.print_s("pdfTeX warning: ");
        let name = self.program_name();
        self.print_s(&name);
        self.print_s(mark);
        self.print_s(message);
        self.print_ln();
    }

    /// The name of the format is that of the program that uses it.
    pub(crate) fn program_name(&self) -> String {
        let format = self.str_text(self.format_ident);
        let name = format
            .split_once("format=")
            .and_then(|(_, rest)| rest.split([' ', ')']).next())
            .unwrap_or("pdftex");
        name.to_owned()
    }

    fn token_register_bytes(&mut self, location: i32) -> Option<Bytes> {
        let p = self.equiv(location);
        if p == NULL {
            return None;
        }
        Some(self.token_bytes(p)).filter(|bytes| !bytes.is_empty())
    }

    // --- what the walk finds ---------------------------------------------------

    pub(crate) fn place_literal(&mut self, mode: LiteralMode, data: Bytes) {
        let (h, v) = (self.ship.cur_h, self.ship.cur_v);
        self.pdf.page.ops.push(PageOp::Literal { mode, h, v, data });
    }

    /// A rule whose lower left corner is at `(h, v)`.
    pub(crate) fn place_rule(
        &mut self,
        h: Scaled,
        v: Scaled,
        width: Scaled,
        height: Scaled,
        origin: u32,
    ) {
        self.pdf.page.ops.push(PageOp::Rule {
            h,
            v,
            width,
            height,
            origin,
        });
    }

    /// Called at the start of each horizontal box: links that are open on the same
    /// level continue in it.
    pub(crate) fn continue_links(&mut self, outer: OuterBox) {
        if !self.pdf.running_links {
            return;
        }
        for k in 0..self.pdf.open_links.len() {
            if self.pdf.open_links[k].level == self.ship.cur_s {
                self.start_link_part(k, outer);
            }
        }
    }

    /// Starts a rectangle of the open link `k` at the current position.
    fn start_link_part(&mut self, k: usize, outer: OuterBox) {
        let link = self.pdf.open_links[k];
        let margin = self.dimen_par(PDF_LINK_MARGIN_CODE);
        let raw = self.rectangle_of(link.size, outer, margin);
        let Some(spec @ Spec::Link { object, .. }) = self.pdf.specs.get(link.spec) else {
            return;
        };
        let (spec, object) = (spec.clone(), *object);
        // Later parts have objects of their own, which nobody can ask for.
        let object = if link.started { 0 } else { object };
        let rect = self.transformed(raw);
        self.pdf
            .page
            .annotations
            .push(PlacedAnnotation { object, rect, spec });
        let part = self.pdf.page.annotations.len() - 1;
        let link = &mut self.pdf.open_links[k];
        link.part = Some(part);
        link.raw = raw;
        link.started = true;
    }

    fn end_link(&mut self) -> R {
        let Some(link) = self.pdf.open_links.pop() else {
            return self.pdf_error(
                "ext4",
                "pdf_link_stack empty, \\pdfendlink used without \\pdfstartlink?",
            );
        };
        if link.level != self.ship.cur_s {
            self.pdf_error("ext4", WRONG_LEVEL)?;
        }
        let Some(part) = link.part else {
            return Ok(());
        };
        if link.size.width == NULL_FLAG {
            let margin = self.dimen_par(PDF_LINK_MARGIN_CODE);
            let raw = PageRect {
                right: self.ship.cur_h.wrapping_add(margin),
                ..link.raw
            };
            let rect = self.transformed(raw);
            if let Some(annotation) = self.pdf.page.annotations.get_mut(part) {
                annotation.rect = rect;
            }
        }
        Ok(())
    }

    /// The area of a node at the current position. Missing dimensions are those of
    /// the box around it.
    fn rectangle_of(&self, size: RuleSize, outer: OuterBox, margin: Scaled) -> PageRect {
        let (h, v) = (self.ship.cur_h, self.ship.cur_v);
        let running = |value: Scaled| value == NULL_FLAG;
        PageRect {
            left: h.wrapping_sub(margin),
            top: if running(size.height) {
                outer.base_line.wrapping_sub(self.height(outer.node))
            } else {
                v.wrapping_sub(size.height)
            }
            .wrapping_sub(margin),
            right: if running(size.width) {
                outer.left_edge.wrapping_add(self.width(outer.node))
            } else {
                h.wrapping_add(size.width)
            }
            .wrapping_add(margin),
            bottom: if running(size.depth) {
                outer.base_line.wrapping_add(self.depth(outer.node))
            } else {
                v.wrapping_add(size.depth)
            }
            .wrapping_add(margin),
        }
    }

    /// The smallest rectangle around `rect` after `\pdfsetmatrix`.
    pub(crate) fn transformed(&self, rect: PageRect) -> PageRect {
        let m = self.pdf.matrix;
        if m == IDENTITY {
            return rect;
        }
        let mut result: Option<PageRect> = None;
        for (x, y) in [
            (rect.left, rect.top),
            (rect.left, rect.bottom),
            (rect.right, rect.top),
            (rect.right, rect.bottom),
        ] {
            let (x, y) = (f64::from(x), f64::from(y));
            let x1 = (m[0] * x + m[2] * y + m[4]).round() as i32;
            let y1 = (m[1] * x + m[3] * y + m[5]).round() as i32;
            let corner = PageRect {
                left: x1,
                top: y1,
                right: x1,
                bottom: y1,
            };
            result = Some(result.map_or(corner, |r| PageRect {
                left: r.left.min(x1),
                top: r.top.min(y1),
                right: r.right.max(x1),
                bottom: r.bottom.max(y1),
            }));
        }
        result.unwrap_or(rect)
    }

    /// Applies the numbers of `\pdfsetmatrix` around the current point. The matrix
    /// is kept for a vertical axis that points downwards.
    fn set_matrix(&mut self, data: &[u8]) -> bool {
        let text = String::from_utf8_lossy(data);
        let numbers: Vec<f64> = text
            .split_whitespace()
            .map_while(|word| word.parse().ok())
            .collect();
        let &[a, b, c, d] = &numbers[..] else {
            return false;
        };
        self.concat_matrix([a, b, c, d, 0.0, 0.0]);
        true
    }

    /// Where a point is after `\pdfsetmatrix`.
    pub(crate) fn transformed_point(&self, h: Scaled, v: Scaled) -> (Scaled, Scaled) {
        let corner = PageRect {
            left: h,
            top: v,
            right: h,
            bottom: v,
        };
        let point = self.transformed(corner);
        (point.left, point.top)
    }

    /// Applies a matrix in PDF units whose origin is the current point.
    pub(crate) fn concat_matrix(&mut self, matrix: Matrix) {
        let [a, b, c, d, right, up] = matrix;
        let (b, c) = (-b, -c);
        let (x, y) = (f64::from(self.ship.cur_h), f64::from(self.ship.cur_v));
        let e = x - a * x - c * y + right * SP_PER_BP;
        let f = y - b * x - d * y - up * SP_PER_BP;
        let m = self.pdf.matrix;
        self.pdf.matrix = [
            m[0] * a + m[2] * b,
            m[1] * a + m[3] * b,
            m[0] * c + m[2] * d,
            m[1] * c + m[3] * d,
            m[0] * e + m[2] * f + m[4],
            m[1] * e + m[3] * f + m[5],
        ];
    }

    /// An explicit space uses the space font, independently of the interword
    /// switch. Loading it at first use preserves engine font numbering.
    fn place_pdf_space(&mut self, h: Scaled, v: Scaled) -> R {
        let font = match self.pdf.space_font_number {
            Some(font) => font,
            None => {
                let name = if self.pdf.space_font.is_empty() {
                    "pdftexspace".to_owned()
                } else {
                    String::from_utf8_lossy(&self.pdf.space_font).into_owned()
                };
                let nom = self.new_string(&name);
                let font = self.read_font_info(NULL_CS, nom, EMPTY_STRING, -1000)?;
                self.pdf.space_font_number = Some(font);
                if font != NULL_FONT {
                    if name == "pdftexspace" {
                        self.pdf_map(false)
                            .map
                            .change('+', "pdftexspace PdfTeX-Space <pdftexspace.pfb");
                    }
                    self.use_pdf_font(font);
                }
                font
            }
        };
        if font != NULL_FONT {
            self.pdf.page.push_char(font, 32, h, v, 0);
        }
        Ok(())
    }

    /// Add a searchable space at the end of the previous glyph. Neither this
    /// character nor a fake space changes the TeX position of the next glyph.
    pub(crate) fn interword_space(&mut self, f: i32, h: Scaled, v: Scaled) -> R {
        let Some(PageOp::Chars {
            font, v: baseline, ..
        }) = self.pdf.page.ops.last()
        else {
            return Ok(());
        };
        if *font != f || *baseline != v {
            return Ok(());
        }
        let Some(last) = self.pdf.page.chars.last() else {
            return Ok(());
        };
        let width = self.char_width(f, self.char_info(f, i32::from(last.code)));
        let end = last.h.wrapping_add(width);
        let size = i64::from(self.fnt(f).size);
        if size <= 0 {
            return Ok(());
        }
        // The gap is rounded to the integer thousandths used in a PDF text array.
        let gap = i64::from(h.wrapping_sub(end)) * 1000;
        let units = (gap + gap.signum() * (size / 2)) / size;
        let minimum = i64::from(self.space(f)) - i64::from(self.space_shrink(f));
        if units * size > minimum * 1000 {
            if self
                .pdf
                .job_map
                .as_ref()
                .is_some_and(|job| job.space_fonts.contains(&f))
            {
                self.pdf.page.push_char(f, 32, end, v, 0);
            } else {
                self.place_pdf_space(end, v)?;
            }
        }
        Ok(())
    }

    /// Shares a lookahead among successive compensations in the same vertical
    /// list. A compensation moves both the cursor and the predicted position
    /// of the next grid node. Recompute the shift there at each compensation.
    pub(crate) fn snap_vertical(
        &mut self,
        p: Ptr,
        this_box: Ptr,
        cur_glue: f64,
        cur_g: Scaled,
        ahead: &mut Option<(Ptr, Scaled)>,
    ) {
        let shift = match self.pdf.specs.get(self.spec_index(p)) {
            Some(Spec::SnapY(..)) => {
                *ahead = None;
                self.snap_shift(p, self.ship.cur_v)
            }
            Some(Spec::SnapYComp(ratio)) => {
                let (node, position) = ahead
                    .get_or_insert_with(|| self.next_snap(self.link(p), this_box, cur_glue, cur_g));
                if *node == NULL {
                    return;
                }
                let shift = per_mille(self.snap_shift(*node, *position), *ratio);
                *position = position.wrapping_add(shift);
                shift
            }
            _ => return,
        };
        self.ship.cur_v = self.ship.cur_v.wrapping_add(shift);
    }

    /// Predict the vertical position with the same glue rounding as vlist_out.
    /// Contents of nested boxes and later compensations are not evaluated.
    fn next_snap(
        &self,
        mut p: Ptr,
        this_box: Ptr,
        mut cur_glue: f64,
        mut cur_g: Scaled,
    ) -> (Ptr, Scaled) {
        let mut v = self.ship.cur_v;
        while p != NULL && !self.is_char_node(p) {
            let advance = match self.type_(p) {
                WHATSIT_NODE if self.subtype(p) == PDF_SNAP_Y_NODE => return (p, v),
                WHATSIT_NODE if self.is_sized_whatsit(p) => {
                    self.height(p).wrapping_add(self.depth(p))
                }
                HLIST_NODE | VLIST_NODE | RULE_NODE => self.height(p).wrapping_add(self.depth(p)),
                KERN_NODE => self.width(p),
                GLUE_NODE => {
                    let g = self.glue_ptr(p);
                    let amount = self.width(g).wrapping_sub(cur_g);
                    self.advance_glue(this_box, g, &mut cur_glue, &mut cur_g);
                    amount.wrapping_add(cur_g)
                }
                _ => 0,
            };
            v = v.wrapping_add(advance);
            p = self.link(p);
        }
        (NULL, v)
    }

    fn snap_shift(&self, p: Ptr, v: Scaled) -> Scaled {
        let Some(Spec::SnapY(width, [stretch, shrink])) = self.pdf.specs.get(self.spec_index(p))
        else {
            return 0;
        };
        if *width <= 0 {
            return 0;
        }
        // Truncate toward zero, including before the reference point.
        let up = v.wrapping_sub(self.pdf.snap_ref_v) % width;
        let down = width.wrapping_sub(up);
        let near_top = shrink.1 != NORMAL || up < shrink.0;
        let near_bottom = stretch.1 != NORMAL || down < stretch.0;
        if near_top && (!near_bottom || up < down) {
            -up
        } else if near_bottom {
            down
        } else {
            0
        }
    }

    /// A thread with running depth continues in the next vertical box of the
    /// same level, even if other articles had beads in between.
    pub(crate) fn continue_thread(&mut self, outer: OuterBox) {
        if let ThreadState::Open { level, size, start } = self.pdf.thread
            && level == self.ship.cur_s
            && size.depth == NULL_FLAG
        {
            let bead = &self.pdf.page.beads[start];
            self.place_bead(outer, size, bead.id.clone(), bead.attr.clone());
        }
    }

    fn place_bead(&mut self, outer: OuterBox, size: RuleSize, id: DestId, attr: Option<Bytes>) {
        let margin = self.dimen_par(PDF_THREAD_MARGIN_CODE);
        let raw = self.transformed(self.rectangle_of(size, outer, 0));
        let rect = PageRect {
            left: raw.left.wrapping_sub(margin),
            right: raw.right.wrapping_add(margin),
            top: raw.top.wrapping_sub(margin),
            bottom: raw.bottom.wrapping_add(margin),
        };
        self.pdf.page.beads.push(PlacedBead { id, attr, rect });
    }

    fn end_thread(&mut self) -> R {
        if let ThreadState::Open { level, size, .. } = std::mem::take(&mut self.pdf.thread) {
            if level != self.ship.cur_s {
                return self.pdf_error(
                    "ext4",
                    "\\pdfendthread ended up in different nesting level than \\pdfstartthread",
                );
            }
            let margin = self.dimen_par(PDF_THREAD_MARGIN_CODE);
            if size.depth == NULL_FLAG
                && let Some(bead) = self.pdf.page.beads.last_mut()
            {
                bead.rect.bottom = self.ship.cur_v.wrapping_add(margin);
            }
        }
        Ok(())
    }

    /// The part of `out_what` for the nodes of `pdfext.rs`, except images and forms.
    pub(crate) fn pdf_node_out(&mut self, p: Ptr, outer: OuterBox) -> R {
        let subtype = self.subtype(p);
        if subtype == PDF_SAVE_POS_NODE {
            self.save_position();
            return Ok(());
        }
        if !self.pdf.shipping {
            return Ok(());
        }
        let (h, v) = (self.ship.cur_h, self.ship.cur_v);
        match subtype {
            PDF_INTERWORD_SPACE_ON_NODE | PDF_INTERWORD_SPACE_OFF_NODE => {
                self.pdf.interword_spaces = subtype == PDF_INTERWORD_SPACE_ON_NODE;
                return Ok(());
            }
            PDF_FAKE_SPACE_NODE => return self.place_pdf_space(h, v),
            PDF_SNAP_REF_POINT_NODE => {
                self.pdf.snap_ref_v = v;
                return Ok(());
            }
            PDF_THREAD_NODE | PDF_START_THREAD_NODE | PDF_END_THREAD_NODE => {
                if self.pdf.thread == ThreadState::Form {
                    return self.pdf_error("ext4", "threads cannot be inside an XForm");
                }
                if subtype != PDF_THREAD_NODE && self.type_(outer.node) == HLIST_NODE {
                    let command = if subtype == PDF_END_THREAD_NODE {
                        "\\pdfendthread"
                    } else {
                        "\\pdfstartthread"
                    };
                    return self.pdf_error("ext4", &format!("{command} ended up in hlist"));
                }
                if subtype == PDF_END_THREAD_NODE {
                    return self.end_thread();
                }
            }
            PDF_SAVE_NODE => {
                let matrix = self.pdf.matrix;
                self.pdf.saved_matrices.push(matrix);
                self.pdf.page.ops.push(PageOp::Save { h, v });
                return Ok(());
            }
            PDF_RESTORE_NODE => {
                match self.pdf.saved_matrices.pop() {
                    Some(matrix) => self.pdf.matrix = matrix,
                    None => self.print_pdf_warning("(\\pdfrestore): missing \\pdfsave"),
                }
                self.pdf.page.ops.push(PageOp::Restore { h, v });
                return Ok(());
            }
            PDF_END_LINK_NODE => return self.end_link(),
            PDF_RUNNING_LINK_OFF_NODE => self.pdf.running_links = false,
            PDF_RUNNING_LINK_ON_NODE => self.pdf.running_links = true,
            _ => {}
        }
        let index = self.spec_index(p);
        let Some(spec) = self.pdf.specs.get(index).cloned() else {
            return Ok(());
        };
        match spec {
            Spec::Literal { mode, data } => self.place_literal(mode, data),
            Spec::LateLiteral { mode, tokens } => {
                self.expand_write_tokens(tokens)?;
                let list = self.def_ref;
                let data = self.token_bytes(list);
                self.flush_list(list);
                self.place_literal(mode, data);
            }
            Spec::ColorStack {
                stack,
                action,
                data,
            } => self.change_color(stack, action, data),
            Spec::SetMatrix(data) => {
                if self.set_matrix(&data) {
                    self.pdf.page.ops.push(PageOp::SetMatrix { h, v, data });
                } else {
                    return self.pdf_error("ext4", "\\pdfsetmatrix needs four numbers");
                }
            }
            Spec::Object(object) if subtype == PDF_REFOBJ_NODE => {
                self.pdf.refer(object);
                self.pdf.page.objects.push(object);
            }
            Spec::Object(_) | Spec::SnapY(..) | Spec::SnapYComp(_) => {}
            #[cfg(feature = "opentype")]
            Spec::Picture { .. } => {}
            Spec::Thread { attr, id } => {
                let size = self.rule_size(p);
                if subtype == PDF_START_THREAD_NODE {
                    self.pdf.thread = ThreadState::Open {
                        level: self.ship.cur_s,
                        size,
                        start: self.pdf.page.beads.len(),
                    };
                }
                self.place_bead(outer, size, id, attr);
            }
            Spec::Annotation { object, .. } => {
                let spec = spec.clone();
                let size = self.rule_size(p);
                let rect = self.transformed(self.rectangle_of(size, outer, 0));
                self.pdf
                    .page
                    .annotations
                    .push(PlacedAnnotation { object, rect, spec });
            }
            Spec::Link { .. } => {
                self.pdf.open_links.push(OpenLink {
                    spec: index,
                    size: self.rule_size(p),
                    level: self.ship.cur_s,
                    part: None,
                    raw: PageRect::default(),
                    started: false,
                });
                self.start_link_part(self.pdf.open_links.len() - 1, outer);
            }
            Spec::Dest { id, kind } => {
                let rect = if kind == DestKind::FitR {
                    let margin = self.dimen_par(PDF_DEST_MARGIN_CODE);
                    self.rectangle_of(self.rule_size(p), outer, margin)
                } else {
                    PageRect {
                        left: h,
                        top: v,
                        right: h,
                        bottom: v,
                    }
                };
                let rect = self.transformed(rect);
                if !Arc::make_mut(&mut self.pdf.dests).insert(id.clone()) {
                    self.warn_about_destination(&id);
                    return Ok(());
                }
                self.pdf.page.dests.push(PlacedDest { id, kind, rect });
            }
        }
        Ok(())
    }

    fn change_color(&mut self, stack: usize, action: StackAction, data: Bytes) {
        let Some(colors) = self.pdf.color_stacks.get_mut(stack) else {
            return;
        };
        match action {
            StackAction::Set => colors.current = data,
            StackAction::Push => {
                let outer = std::mem::replace(&mut colors.current, data);
                colors.saved.push(outer);
            }
            StackAction::Pop => match colors.saved.pop() {
                Some(outer) => colors.current = outer,
                None => {
                    self.print_pdf_warning(&format!(
                        "(\\pdfcolorstack): pop empty color page stack {stack}"
                    ));
                    return;
                }
            },
            StackAction::Current => {}
        }
        let colors = &self.pdf.color_stacks[stack];
        if !colors.current.is_empty() {
            let (mode, data) = (colors.mode, colors.current.clone());
            self.place_literal(mode, data);
        }
    }

    /// An image or form; `v` is the lower edge.
    pub(crate) fn place_object(&mut self, p: Ptr, v: Scaled) {
        #[cfg(feature = "opentype")]
        if let Some(Spec::Picture { special, .. }) = self.pdf.specs.get(self.spec_index(p)) {
            return self.ship_picture(p, special.clone());
        }
        let Some(&Spec::Object(object)) = self.pdf.specs.get(self.spec_index(p)) else {
            return;
        };
        if !self.pdf.shipping {
            return;
        }
        self.pdf.page.ops.push(PageOp::Object {
            object,
            h: self.ship.cur_h,
            v,
            width: self.width(p),
            height: self.height(p).wrapping_add(self.depth(p)),
            origin: self.origin(p),
        });
        if self.subtype(p) == PDF_REFXFORM_NODE && !self.pdf.waiting_forms.contains(&object) {
            self.pdf.waiting_forms.push(object);
        }
    }

    /// `\special` in a PDF page.
    pub(crate) fn special_in_page(&mut self, p: Ptr) {
        let data = self.token_bytes(self.write_tokens(p));
        if self.follows_dvipdfmx() {
            #[cfg(feature = "opentype")]
            if self.unicode {
                self.synch_h();
                self.synch_v();
            }
            return self.execute_special(&data, self.origin(p));
        }
        let starts_with = |text: &[u8], prefix: &[u8]| {
            text.len() >= prefix.len() && text[..prefix.len()].eq_ignore_ascii_case(prefix)
        };
        if !starts_with(&data, b"pdf:") {
            self.print_nl("Non-PDF special ignored!");
            self.print_nl("<special> ");
            for &byte in data.iter().take(SHOWN_SPECIAL) {
                self.print(i32::from(byte));
            }
            if data.len() > SHOWN_SPECIAL {
                self.print_s("...");
            }
            self.print_ln();
            return;
        }
        let rest = &data[4..];
        let (mode, rest) = if starts_with(rest, b"page:") {
            (LiteralMode::Page, &rest[5..])
        } else if starts_with(rest, b"direct:") {
            (LiteralMode::Direct, &rest[7..])
        } else {
            (LiteralMode::SetOrigin, rest)
        };
        self.place_literal(mode, rest.into());
    }

    /// `pdfTeX warning: ...` on a line of its own.
    pub(crate) fn print_pdf_warning(&mut self, message: &str) {
        self.print_ln();
        self.print_s("pdfTeX warning ");
        self.print_s(message);
        self.print_ln();
    }

    /// The first destination of a name counts.
    pub(crate) fn warn_about_destination(&mut self, id: &DestId) {
        if self.int_par(PDF_SUPPRESS_WARNING_DUP_DEST_CODE) > 0 {
            return;
        }
        let name = match id {
            DestId::Number(number) => format!("num{number}"),
            DestId::Name(name) => format!("name{{{}}}", String::from_utf8_lossy(name)),
        };
        self.print_pdf_warning(&format!(
            "(ext4): destination with the same identifier ({name}) has been already used, \
             duplicate ignored"
        ));
        self.show_context();
    }

    // --- the end of the job -------------------------------------------------------

    /// Writes the PDF file with all pages so far and returns its length.
    pub fn write_pdf_file(&mut self) -> usize {
        self.write_pdf_with_counts().0
    }

    fn write_pdf_with_counts(&mut self) -> (usize, ObjectCounts) {
        let (fonts, params) = (self.output_fonts(), self.output_params());
        let map = self.font_map();
        // Forms and images that only `\immediate` or `\pdfrefobj` asked for are in
        // `referenced`, so the state is complete here.
        let mut host = self.host.0.take();
        let document = Document {
            state: &self.pdf,
            fonts: &fonts,
            params,
        };
        let output = write_pdf(&document, map, self.pdf_cache.clone(), host.as_deref_mut());
        self.pdf_cache.end_round();
        self.host.0 = host;
        #[cfg(feature = "opentype")]
        if let Some(message) = output.error {
            let _ = self.fatal_error::<()>(&message);
            return (0, ObjectCounts::default());
        }
        let mut warnings = output.warnings.iter().peekable();
        while let Some(warning) = warnings.next_if(|text| !text.starts_with("(thread)")) {
            self.print_pdf_warning(warning);
        }
        if !self.follows_dvipdfmx() && !self.config.defer_pdf {
            for path in &output.font_files {
                self.print_s(path);
            }
        }
        for warning in warnings {
            self.print_pdf_warning(warning);
        }
        let length = output.data.len();
        let name = self.str_text(self.output_file_name);
        self.outputs.insert(name, output.data.into());
        (length, output.counts)
    }

    /// PDF files with one page each, for the pages with these indices. Links to
    /// other pages point to `whole_file`.
    pub fn single_page_files(&mut self, indices: &[usize], whole_file: &str) -> Vec<Vec<u8>> {
        let (fonts, params) = (self.output_fonts(), self.output_params());
        let map = self.font_map();
        let mut host = self.host.0.take();
        let document = Document {
            state: &self.pdf,
            fonts: &fonts,
            params,
        };
        let files = try_write_single_pages(
            &document,
            indices,
            whole_file,
            map,
            self.pdf_cache.clone(),
            host.as_deref_mut(),
        );
        self.pdf_cache.end_round();
        self.host.0 = host;
        match files {
            Ok(files) => files,
            Err(message) => {
                let _ = self.fatal_error::<()>(&message);
                Vec::new()
            }
        }
    }

    /// Digests of the pages with these indices; see [`PageDigests`].
    pub fn page_digests(&mut self, indices: &[usize]) -> Vec<String> {
        let (fonts, params) = (self.output_fonts(), self.output_params());
        let document = Document {
            state: &self.pdf,
            fonts: &fonts,
            params,
        };
        let mut digests = PageDigests::new(&document);
        indices.iter().map(|&index| digests.digest(index)).collect()
    }

    fn output_fonts(&self) -> Vec<EngineFont> {
        (0..=self.font_ptr).map(|f| self.output_font(f)).collect()
    }

    /// A font whose metrics were made from those of another one has the glyphs of
    /// the font at the start of the chain.
    fn output_font(&self, f: i32) -> EngineFont {
        let (mut base, mut expand, mut shift) = (f, 0, 0);
        while let Some(micro) = &self.fnt(base).micro
            && micro.base_font != NULL_FONT
        {
            match micro.letter_space {
                Some(amount) => shift += per_mille(self.quad(base), amount) / 2,
                None => expand += micro.expand_ratio,
            }
            base = micro.base_font;
        }
        let font = self.fnt(base);
        let (area, name) = (self.str_text(font.area), self.str_text(font.name));
        EngineFont {
            tfm: format!("{area}{name}"),
            size: self.fnt(f).size,
            expand,
            shift,
        }
    }

    fn output_params(&mut self) -> OutputParams {
        if self.follows_dvipdfmx() {
            return self.output_params_of_specials();
        }
        let byte = |value: i32, or: u8| u8::try_from(value).unwrap_or(or);
        let pages_attr = self.token_register_bytes(PDF_PAGES_ATTR_LOC);
        OutputParams {
            compress_level: self.int_par(PDF_COMPRESS_LEVEL_CODE).clamp(0, 9) as u32,
            object_streams: self.int_par(PDF_OBJCOMPRESSLEVEL_CODE) > 0,
            separate_info: self.int_par(PDF_OBJCOMPRESSLEVEL_CODE) < 3,
            version: (
                byte(self.int_par(PDF_MAJOR_VERSION_CODE), 1).max(1),
                byte(self.int_par(PDF_MINOR_VERSION_CODE), 4),
            ),
            decimal_digits: self.int_par(PDF_DECIMAL_DIGITS_CODE).clamp(0, 4) as usize,
            bitmap_resolution: match self.pdf_pk_resolution() {
                0 => 600,
                resolution => resolution.clamp(72, 8000),
            },
            to_unicode: self.int_par(PDF_GEN_TOUNICODE_CODE) > 0,
            char_sets: self.int_par(PDF_OMIT_CHARSET_CODE) <= 0,
            proc_sets: match self.int_par(PDF_OMIT_PROCSET_CODE) {
                0 => self.int_par(PDF_MAJOR_VERSION_CODE) < 2,
                omit => omit < 0,
            },
            hidden_info: self.int_par(PDF_SUPPRESS_PTEX_INFO_CODE),
            pages_attr: pages_attr.map(|bytes| bytes.to_vec()).unwrap_or_default(),
            omit_info: self.int_par(PDF_OMIT_INFO_DICT_CODE) > 0,
            trapped: true,
            creation_date: (self.int_par(PDF_INFO_OMIT_DATE_CODE) <= 0)
                .then(|| pdf_date(self.config.epoch_seconds)),
            follow_references: false,
            #[cfg(feature = "opentype")]
            xetex_pictures: false,
        }
    }

    /// Only the first map command can suppress the default map.
    fn pdf_map(&mut self, suppress_default: bool) -> &mut JobMap {
        if self.pdf.job_map.is_none() {
            let mut job = JobMap {
                suppress_default,
                ..JobMap::default()
            };
            if !suppress_default && let Some(file) = self.host_file("pdftex.map", FileKind::FontMap)
            {
                self.print_s(&format!("{{{}}}", file.path));
                job.map = self.pdf_cache.font_map(file.data);
            }
            self.pdf.job_map = Some(Arc::new(job));
        }
        Arc::make_mut(self.pdf.job_map.as_mut().unwrap())
    }

    pub(crate) fn use_pdf_font(&mut self, font: i32) {
        if self.follows_dvipdfmx() || self.pdf_output() <= 0 || self.fnt(font).used {
            return;
        }
        let name = self.output_font(font).tfm;
        self.fnt_mut(font).used = true;
        let job = self.pdf_map(false);
        job.used.insert(name.clone());
        let Some(encoding) = job.map.lookup(&name).and_then(|entry| entry.encoding_file) else {
            return;
        };
        let space = match job.encodings.get(&encoding) {
            Some(&space) => space,
            None => {
                let space = if let Some(file) = self.host_file(&encoding, FileKind::Encoding) {
                    self.print_s(&format!("{{{}}}", file.path));
                    let names = self.pdf_cache.encoding(&encoding, file.data);
                    names.get(32).and_then(Option::as_deref) == Some("space")
                } else {
                    false
                };
                self.pdf_map(false).encodings.insert(encoding, space);
                space
            }
        };
        if space && self.expand_ratio(font) == 0 {
            self.pdf_map(false).space_fonts.insert(font);
        }
    }

    pub(crate) fn change_pdf_map(&mut self, is_file: bool, mode: char, item: &str) {
        if self.follows_dvipdfmx() {
            self.pdf.map_changes.push((is_file, mode, item.to_owned()));
            return;
        }
        let quiet = self.pdf_suppress_warning_dup_map() > 0;
        let job = self.pdf_map(mode == ' ');
        if item.is_empty() {
            return;
        }
        if !is_file {
            if let Some(warning) = job.change(mode, item, quiet) {
                self.program_warning(&warning, ": ");
            }
            return;
        }
        let file = self.host_file(item, FileKind::FontMap).or_else(|| {
            if item.ends_with(".map") {
                None
            } else {
                self.host_file(&format!("{item}.map"), FileKind::FontMap)
            }
        });
        let Some(file) = file else {
            self.program_warning(&format!("(file {item}): cannot open font map file"), " ");
            return;
        };
        self.print_s(&format!("{{{}", file.path));
        let name = if !item.ends_with(".map") && file.path.ends_with(".map") {
            format!("{item}.map")
        } else {
            item.to_owned()
        };
        for line in String::from_utf8_lossy(&file.data).lines() {
            if let Some(warning) = self.pdf_map(false).change(mode, line, quiet) {
                self.program_warning(&format!("(file {name}): {warning}"), " ");
            }
        }
        self.print_s("}");
    }

    /// The DVI driver defers map changes until the PDF is written.
    fn font_map(&mut self) -> FontMap {
        if let Some(job) = &self.pdf.job_map {
            return job.map.clone();
        }
        if !self.follows_dvipdfmx() && self.pdf.map_changes.is_empty() {
            return FontMap::default();
        }
        let changes = std::mem::take(&mut self.pdf.map_changes);
        // An entry without `+`, `-` or `=` replaces the default file.
        let keep_default = changes.iter().all(|&(_, mode, _)| mode != ' ');
        let mut map = match self.host_file("pdftex.map", FileKind::FontMap) {
            Some(file) if keep_default => self.pdf_cache.font_map(file.data),
            _ => FontMap::new(b""),
        };
        for (is_file, mode, text) in &changes {
            if !is_file {
                map.change(*mode, text);
            } else if let Some(file) = self.host_file(text, FileKind::FontMap) {
                for line in String::from_utf8_lossy(&file.data).lines() {
                    map.change(*mode, line);
                }
            }
        }
        self.pdf.map_changes = changes;
        map
    }

    /// The part of `close_output` for PDF.
    pub(crate) fn close_pdf(&mut self) {
        self.pdf.shipping = false;
        if self.ship.total_pages == 0 {
            self.print_nl("No pages of output.");
            self.log_pdf_statistics(ObjectCounts {
                total: self.pdf.objects.len(),
                ..ObjectCounts::default()
            });
            return;
        }
        if !self.follows_dvipdfmx() {
            // The job ends here in any case, so a fatal error does not matter.
            let _ = self.check_pdf_version();
        }
        let (length, counts) = if self.config.defer_pdf {
            (0, ObjectCounts::default())
        } else {
            self.write_pdf_with_counts()
        };
        #[cfg(feature = "opentype")]
        if !self.config.defer_pdf && length == 0 {
            return;
        }
        self.print_nl("Output written on ");
        self.slow_print(self.output_file_name);
        self.print_s(" (");
        self.print_int(self.ship.total_pages);
        self.print_s(" page");
        if self.ship.total_pages != 1 {
            self.print_char(i32::from(b's'));
        }
        if self.follows_dvipdfmx() {
            return self.print_s(").");
        }
        self.print_s(", ");
        self.print_int(length as i32);
        self.print_s(" bytes).");
        self.log_pdf_statistics(counts);
    }

    /// The PDF transcript counts the words that pdfTeX allocates for object
    /// records and font tables. These are independent of the size of Rust values.
    fn log_pdf_statistics(&mut self, counts: ObjectCounts) {
        use std::io::Write as _;

        if !self.log_opened || self.config.defer_pdf || self.follows_dvipdfmx() {
            return;
        }
        let destinations = self
            .pdf
            .dests
            .iter()
            .filter(|id| matches!(id, DestId::Name(_)))
            .count();
        let mut words = 1;
        for page in self.pdf.pages.iter() {
            words += 5 * page.beads.len();
        }
        for object in self.pdf.objects.iter() {
            words += match object {
                Object::Raw(_) => 4,
                Object::Image(_) => 5,
                Object::Form(_) => 6,
                Object::Outline(_) => 8,
                _ => 0,
            };
        }
        for f in FONT_BASE..=self.font_ptr {
            if let Some(micro) = &self.fnt(f).micro {
                words += micro.pdf_words();
            }
        }
        let log = &mut self.log_file;
        let _ = writeln!(log, "\nPDF statistics:");
        let _ = writeln!(
            log,
            " {} PDF objects out of {} (max. 8388607)",
            counts.total,
            table_size(counts.total, 1000, 8_388_607)
        );
        if counts.streams > 0 {
            let plural = if counts.streams == 1 { "" } else { "s" };
            let _ = writeln!(
                log,
                " {} compressed objects within {} object stream{plural}",
                counts.compressed, counts.streams
            );
        }
        let _ = writeln!(
            log,
            " {destinations} named destinations out of {} (max. 500000)",
            table_size(destinations, 1000, 500_000)
        );
        let _ = writeln!(
            log,
            " {words} words of extra memory for PDF output out of {} (max. 10000000)",
            table_size(words, 10000, 10_000_000)
        );
    }
}

fn table_size(used: usize, mut size: usize, limit: usize) -> usize {
    while size < used && size < limit {
        size += size / 5;
    }
    size.min(limit)
}

impl FontMicro {
    fn pdf_words(&self) -> usize {
        if self.expand_ratio != 0 {
            // Instances share the base font's tables.
            0
        } else if self.auto_expand {
            // Auto-expansion materializes all eight tables at once.
            8 * 256
        } else {
            self.lp_code.len()
                + self.rp_code.len()
                + self.ef_code.len()
                + self.kn_bs_code.len()
                + self.st_bs_code.len()
                + self.sh_bs_code.len()
                + self.kn_bc_code.len()
                + self.kn_ac_code.len()
        }
    }
}

/// `D:YYYYMMDDhhmmssZ`
pub(crate) fn pdf_date(epoch_seconds: i64) -> String {
    let days = epoch_seconds.div_euclid(86_400);
    let seconds = epoch_seconds.rem_euclid(86_400);
    // Days are counted in eras of 400 years that start on March 1.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = (shifted_month + 2) % 12 + 1;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "D:{year:04}{month:02}{day:02}{:02}{:02}{:02}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapping_handles_an_empty_grid_and_a_missing_target() {
        let mut engine = Engine::initex(Config::default(), None);
        let input = concat!(
            r"\catcode123=1 \catcode125=2 \pdfoutput=1 \pdfpageheight=100pt \pdfvorigin=0pt ",
            r"\shipout\vbox{\kern3pt\pdfsnapy0pt plus1fil minus1fil\pdfsnapycomp500 \pdfsavepos}\end"
        );
        assert_eq!(engine.run(input), SPOTLESS);
        assert_eq!(engine.pdf.last_y_pos, 97 * 65536);
        let mut bad = Engine::initex(Config::default(), None);
        let status =
            bad.run(r"\catcode123=1 \catcode125=2 \pdfoutput=1 \setbox0=\vbox{\pdfsnapy-1pt}\end");
        assert_ne!(status, SPOTLESS);
        assert!(String::from_utf8_lossy(&bad.term_out).contains("negative snap glue"));
    }

    #[test]
    fn article_beads_end_at_the_page_and_change_the_preview() {
        fn article(number: i32) -> Box<Engine> {
            let mut engine = Engine::initex(Config::default(), None);
            let input = format!(
                r"\catcode123=1 \catcode125=2 \pdfoutput=1 \pdfcompresslevel=0
                  \shipout\vbox{{\pdfstartthread num{number} \hrule width5bp height2bp}}
                  \shipout\vbox{{\hrule width5bp height2bp\pdfendthread}}\end"
            )
            .replace('\n', " ");
            let status = engine.run(&input);
            let log = String::from_utf8_lossy(&engine.log_file);
            assert_eq!(status, SPOTLESS, "{log}");
            assert!(
                log.contains(" 6 words of extra memory for PDF output"),
                "{log}"
            );
            engine
        }
        let mut original = article(4);
        let mut changed = article(5);
        let first = original.page_digests(&[0, 1]);
        let second = changed.page_digests(&[0, 1]);
        assert_ne!(first[0], second[0]);
        assert_eq!(first[1], second[1]);
        let files = original.single_page_files(&[0, 1], "paper.pdf");
        assert!(String::from_utf8_lossy(&files[0]).contains("/Title (4)"));
        assert!(!String::from_utf8_lossy(&files[1]).contains("/Threads"));
        assert_eq!(original.pdf.thread, ThreadState::Closed);
    }

    #[test]
    fn article_errors_report_the_box_context() {
        for (boxes, message) in [
            (
                r"\shipout\hbox{\pdfstartthread num1 }",
                r"\pdfstartthread ended up in hlist",
            ),
            (
                r"\shipout\hbox{\pdfendthread}",
                r"\pdfendthread ended up in hlist",
            ),
            (
                r"\shipout\vbox{\pdfstartthread num1 \vbox{\pdfendthread}}",
                "different nesting level",
            ),
            (
                r"\setbox0=\hbox{\pdfthread num1 }\immediate\pdfxform0",
                "threads cannot be inside an XForm",
            ),
        ] {
            let mut engine = Engine::initex(Config::default(), None);
            let status = engine.run(&format!(
                r"\catcode123=1 \catcode125=2 \pdfoutput=1 {boxes}\end"
            ));
            let log = String::from_utf8_lossy(&engine.log_file);
            assert_ne!(status, SPOTLESS, "{log}");
            let term = String::from_utf8_lossy(&engine.term_out);
            assert!(term.contains(message), "{log}\n{term}");
        }
    }

    #[test]
    fn pdf_statistics_use_the_actual_cross_reference_counts() {
        for (level, compressed) in [(0, 0), (1, 4), (2, 4), (3, 5)] {
            let mut engine = Engine::initex(Config::default(), None);
            let input = format!(
                r"\catcode123=1 \catcode125=2 \pdfoutput=1 \pdfminorversion=5
                  \pdfcompresslevel=0 \pdfobjcompresslevel={level}
                  \shipout\hbox{{\vrule width1pt height1pt}}\end"
            )
            .replace('\n', " ");
            assert_eq!(engine.run(&input), SPOTLESS);
            let log = String::from_utf8_lossy(&engine.log_file);
            let data = &engine.outputs["texput.pdf"];
            let pdf = lopdf::Document::load_mem(data).unwrap();
            let objects = if level == 0 { 6 } else { 8 };
            assert_eq!(
                pdf.trailer.get(b"Size").unwrap().as_i64().unwrap(),
                objects + 1
            );
            assert!(
                log.contains(&format!("{objects} PDF objects out of 1000")),
                "{log}"
            );
            if level == 0 {
                assert!(!log.contains("compressed objects"));
            } else {
                assert!(
                    log.contains(&format!(
                        "{compressed} compressed objects within 1 object stream\n"
                    )),
                    "{log}"
                );
                let bytes = String::from_utf8_lossy(data);
                assert!(bytes.contains(&format!("/N {compressed}\n")));
                assert!(!bytes.contains("/FlateDecode"));
            }
            assert!(!String::from_utf8_lossy(&engine.term_out).contains("PDF statistics:"));
        }
    }

    #[test]
    fn pdf_statistics_account_for_reserved_objects_and_unshipped_forms() {
        let mut engine = Engine::initex(Config::default(), None);
        let status = engine.run(r"\catcode123=1 \catcode125=2 \pdfoutput=1 \pdfobj reserveobjnum \pdfobj{42} \setbox0=\hbox{} \pdfxform0 \end");
        let log = String::from_utf8_lossy(&engine.log_file);
        assert_eq!(status, SPOTLESS, "{log}");
        assert!(
            log.ends_with(
                "No pages of output.\nPDF statistics:\n \
             3 PDF objects out of 1000 (max. 8388607)\n \
             0 named destinations out of 1000 (max. 500000)\n \
             11 words of extra memory for PDF output out of 10000 (max. 10000000)\n\n"
            ),
            "{log}"
        );
        let mut dvi = Engine::initex(Config::default(), None);
        assert_eq!(dvi.run(r"\pdfoutput=0 \end"), SPOTLESS);
        assert!(!String::from_utf8_lossy(&dvi.log_file).contains("PDF statistics:"));
    }

    #[test]
    fn pdf_table_capacities_and_font_words() {
        assert_eq!(table_size(1000, 1000, 500_000), 1000);
        assert_eq!(table_size(1300, 1000, 500_000), 1440);
        assert_eq!(table_size(2074, 1000, 500_000), 2487);
        assert_eq!(table_size(500_000, 1000, 500_000), 500_000);
        let mut micro = FontMicro::default();
        assert_eq!(micro.pdf_words(), 0);
        micro.lp_code.resize(256, 0);
        assert_eq!(micro.pdf_words(), 256);
        micro.auto_expand = true;
        assert_eq!(micro.pdf_words(), 2048);
        micro.expand_ratio = 10;
        assert_eq!(micro.pdf_words(), 0);
    }

    #[test]
    fn magnification_scales_the_sheet_and_links_once() {
        let mut engine = Engine::initex(Config::default(), None);
        let input = include_str!("../tests/programs/pdf_mag.tex")
            .lines()
            .filter(|line| !line.starts_with('%'))
            .collect::<Vec<_>>()
            .join(" ");
        let status = engine.run(&input);
        assert_eq!(
            status,
            SPOTLESS,
            "{}",
            String::from_utf8_lossy(&engine.log_file)
        );
        let pdf = String::from_utf8_lossy(&engine.outputs["texput.pdf"]);
        assert!(pdf.contains("/MediaBox [0 0 250 125]"), "{pdf}");
        assert!(pdf.contains("/MediaBox [0 0 32.5 43.75]"));
        assert_eq!(pdf.matches("1.25 0 0 1.25 0 0 cm").count(), 2);
        assert!(pdf.contains("/BBox [0 0 6 5]"));
        assert!(pdf.contains("/Rect [12.5 100 20 106.25]"));
        assert!(pdf.contains("/FitR 12.5 100 20 106.25"));
        assert!(pdf.contains("/XYZ 12.5 101.25 1.5"));
        assert!((f64::from(engine.pdf.last_x_pos) / SP_PER_BP - 10.0).abs() < 0.001);
        assert!((f64::from(engine.pdf.last_y_pos) / SP_PER_BP - 81.0).abs() < 0.001);
        // A page in the preview links to the physical position in the full PDF.
        let files = engine.single_page_files(&[1], "paper.pdf");
        let file = String::from_utf8_lossy(&files[0]);
        assert!(file.contains("/D [0 /XYZ 12.5 101.25 1.5]"), "{file}");
    }

    #[test]
    fn pdf_magnification_is_fixed_at_shipout() {
        let mut engine = Engine::initex(Config::default(), None);
        engine.run(r"\catcode123=1 \catcode125=2 \pdfoutput=1 \mag=750 \shipout\hbox{} \mag=2000 \shipout\hbox{} \end");
        assert!(String::from_utf8_lossy(&engine.log_file).contains("Incompatible magnification"));
        assert_eq!(engine.pdf.pages.len(), 2);
        assert!(engine.pdf.pages.iter().all(|page| page.mag == Some(750)));
        let page = engine.pdf.pages.get(0).unwrap();
        assert_eq!(page.magnify(-2), -2.0);
        assert_eq!(page.magnify(2), 2.0);
    }

    #[test]
    fn dates() {
        assert_eq!(pdf_date(0), "D:19700101000000Z");
        assert_eq!(pdf_date(1_000_000_000), "D:20010909014640Z");
        assert_eq!(pdf_date(951_782_400), "D:20000229000000Z");
        assert_eq!(pdf_date(1_735_689_599), "D:20241231235959Z");
    }

    #[test]
    fn a_matrix_turns_rectangles_around_the_current_point() {
        let mut e = Engine::blank(Config::default(), None);
        (e.ship.cur_h, e.ship.cur_v) = (100, 200);
        assert!(!e.set_matrix(b"1 0 0"));
        assert!(e.set_matrix(b"0 1 -1 0"));
        // 90 degrees to the left: what is on the right goes up.
        let rect = PageRect {
            left: 100,
            top: 190,
            right: 130,
            bottom: 200,
        };
        let turned = PageRect {
            left: 90,
            top: 170,
            right: 100,
            bottom: 200,
        };
        assert_eq!(e.transformed(rect), turned);
    }
}
