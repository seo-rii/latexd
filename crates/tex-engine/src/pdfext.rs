//! The commands of pdfTeX that make PDF objects and page contents.
//!
//! What a command describes is kept in `PdfState`. Its whatsit node has only the
//! dimensions and a number, so nodes can be copied and flushed without care.

use std::sync::Arc;

use crate::constants::*;
use crate::extcodes::*;
use crate::host::FileKind;
use crate::pdf::image::{ImageInfo, ImageKind, PageBox};
use crate::pdf::page::{Bytes, DestId, DestKind, LiteralMode};
use crate::pdfconv::big_points;
use crate::pdfstate::*;
use crate::state::*;

/// Words of a whatsit node with one of the subtypes above `SET_LANGUAGE_CODE`:
/// type, width, depth, height and the index of its `Spec`.
pub const PDF_NODE_SIZE: i32 = 5;
const SPEC_OFFSET: i32 = 4;

/// 1 inch * 100 in scaled points.
const HUNDRED_INCHES: f64 = 473_628_672.0;

/// True for the whatsit subtypes that are laid out by this module.
pub fn is_pdf_node(subtype: i32) -> bool {
    subtype >= PDFTEX_FIRST_EXTENSION_CODE
}

fn to_scaled(value: f64) -> Scaled {
    value
        .round()
        .clamp(-f64::from(MAX_DIMEN), f64::from(MAX_DIMEN)) as i32
}

/// Completes the dimensions of an object with the natural size `width` x
/// `height`: what is missing follows from the proportions.
fn scaled_to_rule(rule: RuleSize, width: Scaled, height: Scaled) -> RuleSize {
    let (w, h) = (f64::from(width), f64::from(height));
    let given = |value: Scaled| (value != NULL_FLAG).then_some(value);
    let (rw, rh, rd) = (given(rule.width), given(rule.height), given(rule.depth));
    let total = match (rw, rh, rd) {
        (_, Some(height), depth) => f64::from(height) + f64::from(depth.unwrap_or(0)),
        (Some(width), None, _) => f64::from(width) * h / w,
        (None, None, _) => h,
    };
    let depth = rd.unwrap_or(0);
    RuleSize {
        width: rw.unwrap_or_else(|| to_scaled(total * w / h)),
        height: rh.unwrap_or_else(|| to_scaled(total).wrapping_sub(depth)),
        depth,
    }
}

impl Engine {
    // --- nodes ---------------------------------------------------------------

    pub(crate) fn spec_index(&self, p: Ptr) -> usize {
        self.info(p + SPEC_OFFSET) as usize
    }

    pub(crate) fn rule_size(&self, p: Ptr) -> RuleSize {
        RuleSize {
            width: self.width(p),
            height: self.height(p),
            depth: self.depth(p),
        }
    }

    /// True for the nodes that take space like a rule.
    #[inline]
    pub(crate) fn is_sized_whatsit(&self, p: Ptr) -> bool {
        #[cfg(feature = "opentype")]
        if matches!(
            self.subtype(p),
            crate::nativeword::NATIVE_WORD
                | crate::xetexcodes::XETEX_PIC_FILE
                | crate::xetexcodes::XETEX_PDF_FILE
        ) {
            return true;
        }
        matches!(self.subtype(p), PDF_REFXFORM_NODE | PDF_REFXIMAGE_NODE)
    }

    pub(crate) fn append_pdf_node(
        &mut self,
        subtype: i32,
        size: RuleSize,
        spec: Spec,
        origin: u32,
    ) {
        let index = self.pdf.specs.push(spec);
        self.new_whatsit(subtype, PDF_NODE_SIZE);
        let tail = self.cur_list.tail;
        self.set_origin(tail, origin);
        self.set_width(tail, size.width);
        self.set_height(tail, size.height);
        self.set_depth(tail, size.depth);
        self.set_info(tail + SPEC_OFFSET, index as i32);
        self.set_link(tail + SPEC_OFFSET, NULL);
    }

    // --- scanning --------------------------------------------------------------

    /// Characters of a token list with a reference count.
    pub(crate) fn token_bytes(&mut self, p: Ptr) -> Bytes {
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        let list = self.link(p);
        self.show_token_list(list, NULL, i32::MAX);
        self.selector = old_setting;
        let start = self.str_start.get(self.str_ptr);
        let bytes = (start..self.pool_ptr)
            .map(|k| self.str_pool.get(k))
            .collect();
        self.pool_ptr = start;
        bytes
    }

    /// Scans an expanded general text.
    pub(crate) fn scan_pdf_text(&mut self) -> R<Bytes> {
        self.scan_toks(false, true)?;
        let list = self.def_ref;
        let bytes = self.token_bytes(list);
        self.flush_list(list);
        Ok(bytes)
    }

    fn scan_text_after(&mut self, keyword: &str) -> R<Option<Bytes>> {
        if self.scan_keyword(keyword)? {
            return self.scan_pdf_text().map(Some);
        }
        Ok(None)
    }

    /// Scans `width`, `height` and `depth` in any order.
    fn scan_rule_size(&mut self) -> R<RuleSize> {
        let mut size = RuleSize {
            width: NULL_FLAG,
            height: NULL_FLAG,
            depth: NULL_FLAG,
        };
        loop {
            let slot = if self.scan_keyword("width")? {
                &mut size.width
            } else if self.scan_keyword("height")? {
                &mut size.height
            } else if self.scan_keyword("depth")? {
                &mut size.depth
            } else {
                return Ok(size);
            };
            self.scan_normal_dimen()?;
            *slot = self.cur_val;
        }
    }

    /// Tells that a command has no use in a DVI file.
    pub(crate) fn need_pdf_mode(&mut self, name: &str) -> R {
        if self.pdf_output() > 0 {
            return Ok(());
        }
        let place = format!("\\{name}");
        self.pdf_error(&place, "not allowed in DVI mode (\\pdfoutput <= 0)")
    }

    /// An error of these commands. pdfTeX ends the job; a preview can go on.
    pub(crate) fn pdf_error(&mut self, place: &str, message: &str) -> R {
        self.print_err("pdfTeX error (");
        self.print_s(place);
        self.print_s("): ");
        self.print_s(message);
        self.help(&["The command is ignored."]);
        self.error()
    }

    fn positive_int(&mut self, what: &str) -> R<Option<i32>> {
        self.scan_int()?;
        if self.cur_val > 0 {
            return Ok(Some(self.cur_val));
        }
        self.pdf_error("ext1", &format!("{what} must be positive"))?;
        Ok(None)
    }

    /// `name{...}` or `num N`.
    fn scan_identifier(&mut self) -> R<Option<DestId>> {
        if let Some(name) = self.scan_text_after("name")? {
            return Ok(Some(DestId::Name(name)));
        }
        if self.scan_keyword("num")? {
            return Ok(self.positive_int("num identifier")?.map(DestId::Number));
        }
        self.pdf_error("ext1", "identifier type missing")?;
        Ok(None)
    }

    fn scan_action(&mut self) -> R<Arc<Action>> {
        let nothing = Action::User(Arc::from([]));
        let action = if let Some(data) = self.scan_text_after("user")? {
            Action::User(data)
        } else {
            let goto = self.scan_keyword("goto")?;
            if !goto && !self.scan_keyword("thread")? {
                self.pdf_error("ext1", "action type missing")?;
                return Ok(Arc::new(nothing));
            }
            let file = self.scan_text_after("file")?;
            if goto && self.scan_keyword("struct")? {
                // A structure destination comes before the ordinary one.
                if self.scan_text_after("name")?.is_none() {
                    self.scan_keyword("num")?;
                    self.scan_int()?;
                }
            }
            if goto && self.scan_keyword("page")? {
                let page = self.positive_int("page number")?.unwrap_or(1);
                let view = self.scan_pdf_text()?;
                let new_window = self.scan_new_window()?;
                Action::Goto {
                    file,
                    target: Target::Page(page, view),
                    new_window,
                }
            } else {
                match self.scan_identifier()? {
                    None => nothing,
                    Some(id) if goto => {
                        let new_window = self.scan_new_window()?;
                        Action::Goto {
                            file,
                            target: Target::Dest(id),
                            new_window,
                        }
                    }
                    Some(id) => Action::Thread { file, id },
                }
            }
        };
        Ok(Arc::new(action))
    }

    fn scan_new_window(&mut self) -> R<Option<bool>> {
        let choice = if self.scan_keyword("newwindow")? {
            Some(true)
        } else if self.scan_keyword("nonewwindow")? {
            Some(false)
        } else {
            return Ok(None);
        };
        // 443: a space may follow.
        self.scan_optional_space()?;
        Ok(choice)
    }

    // --- the commands ------------------------------------------------------------

    /// The part of `do_extension` for the commands of pdfTeX.
    pub fn do_pdf_extension(&mut self) -> R {
        let code = self.cur_chr;
        let origin = self.cur_org;
        let no_size = RuleSize {
            width: 0,
            height: 0,
            depth: 0,
        };
        let any_mode = matches!(
            code,
            PDF_SAVE_POS_NODE
                | PDF_INFO_CODE
                | PDF_CATALOG_CODE
                | PDF_TRAILER_CODE
                | PDF_TRAILER_ID_CODE
                | PDF_GLYPH_TO_UNICODE_CODE
        );
        if !any_mode {
            self.need_pdf_mode(
                extended_name(self.config.program, EXTENSION, code).unwrap_or_default(),
            )?;
        }
        match code {
            PDF_LITERAL_NODE => {
                let late = self.scan_keyword("shipout")?;
                let mode = if self.scan_keyword("direct")? {
                    LiteralMode::Direct
                } else if self.scan_keyword("page")? {
                    LiteralMode::Page
                } else {
                    LiteralMode::SetOrigin
                };
                let spec = if late {
                    self.scan_toks(false, false)?;
                    Spec::LateLiteral {
                        mode,
                        tokens: self.def_ref,
                    }
                } else {
                    let data = self.scan_pdf_text()?;
                    Spec::Literal { mode, data }
                };
                self.append_pdf_node(code, no_size, spec, origin);
            }
            PDF_COLORSTACK_NODE => {
                if let Some(spec) = self.scan_color_stack()? {
                    self.append_pdf_node(code, no_size, spec, origin);
                }
            }
            PDF_SETMATRIX_NODE => {
                let data = self.scan_pdf_text()?;
                self.append_pdf_node(code, no_size, Spec::SetMatrix(data), origin);
            }
            PDF_SAVE_NODE
            | PDF_RESTORE_NODE
            | PDF_SAVE_POS_NODE
            | PDF_END_LINK_NODE
            | PDF_RUNNING_LINK_OFF_NODE
            | PDF_RUNNING_LINK_ON_NODE
            | PDF_END_THREAD_NODE
            | PDF_SNAP_REF_POINT_NODE
            | PDF_INTERWORD_SPACE_ON_NODE
            | PDF_INTERWORD_SPACE_OFF_NODE
            | PDF_FAKE_SPACE_NODE => {
                if code == PDF_END_LINK_NODE && self.cur_list.mode.abs() == VMODE {
                    return self.pdf_error("ext1", "\\pdfendlink cannot be used in vertical mode");
                }
                self.append_pdf_node(code, no_size, Spec::Object(0), origin);
            }
            PDF_SNAP_Y_NODE => {
                self.scan_glue(GLUE_VAL)?;
                let glue = self.cur_val;
                let parts = [
                    (self.stretch(glue), self.stretch_order(glue)),
                    (self.shrink(glue), self.shrink_order(glue)),
                ];
                let width = self.width(glue);
                self.delete_glue_ref(glue);
                if width < 0 {
                    return self.pdf_error("ext1", "negative snap glue");
                }
                let spec = Spec::SnapY(width, parts);
                self.append_pdf_node(code, no_size, spec, origin);
            }
            PDF_SNAP_Y_COMP_NODE => {
                self.scan_int()?;
                let spec = Spec::SnapYComp(self.cur_val.clamp(0, 1000));
                self.append_pdf_node(code, no_size, spec, origin);
            }
            PDF_OBJ_CODE => self.scan_raw_object()?,
            PDF_REFOBJ_NODE => {
                self.scan_int()?;
                let object = self.cur_val;
                if matches!(
                    self.pdf.object(object),
                    Some(Object::Raw(_) | Object::Reserved)
                ) {
                    self.append_pdf_node(code, no_size, Spec::Object(object), origin);
                } else {
                    self.pdf_error("ext1", "cannot find referenced object")?;
                }
            }
            PDF_XFORM_CODE => self.scan_form()?,
            PDF_REFXFORM_NODE => {
                self.scan_int()?;
                let object = self.cur_val;
                let Some(Object::Form(form)) = self.pdf.object(object) else {
                    return self.pdf_error("ext1", "cannot find referenced object");
                };
                let size = RuleSize {
                    width: form.width,
                    height: form.height,
                    depth: form.depth,
                };
                self.append_pdf_node(code, size, Spec::Object(object), origin);
            }
            PDF_XIMAGE_CODE => self.scan_image()?,
            PDF_REFXIMAGE_NODE => {
                self.scan_int()?;
                let object = self.cur_val;
                let Some(Object::Image(image)) = self.pdf.object(object) else {
                    return self.pdf_error("ext1", "cannot find referenced object");
                };
                let size = RuleSize {
                    width: image.width,
                    height: image.height,
                    depth: image.depth,
                };
                self.append_pdf_node(code, size, Spec::Object(object), origin);
            }
            PDF_ANNOT_NODE => {
                if self.scan_keyword("reserveobjnum")? {
                    self.pdf.last_annot = self.pdf.new_object(Object::Reserved);
                    self.scan_optional_space()?;
                    return Ok(());
                }
                let object = self.scan_object_number()?;
                let size = self.scan_rule_size()?;
                let data = self.scan_pdf_text()?;
                self.pdf.last_annot = object;
                self.append_pdf_node(code, size, Spec::Annotation { object, data }, origin);
            }
            PDF_START_LINK_NODE => {
                if self.cur_list.mode.abs() == VMODE {
                    return self
                        .pdf_error("ext1", "\\pdfstartlink cannot be used in vertical mode");
                }
                let size = self.scan_rule_size()?;
                let attr = self.scan_text_after("attr")?;
                let action = self.scan_action()?;
                let object = if self.pdf.numbers_links {
                    self.pdf.new_object(Object::Reserved)
                } else {
                    0
                };
                let spec = Spec::Link {
                    object,
                    attr,
                    action,
                };
                self.append_pdf_node(code, size, spec, origin);
                self.pdf.last_link = self.pdf.specs.len().checked_sub(1);
            }
            PDF_DEST_NODE => self.scan_dest(origin)?,
            PDF_THREAD_NODE | PDF_START_THREAD_NODE => {
                let size = self.scan_rule_size()?;
                let attr = self.scan_text_after("attr")?;
                if let Some(id) = self.scan_identifier()? {
                    self.append_pdf_node(code, size, Spec::Thread { attr, id }, origin);
                }
            }
            PDF_OUTLINE_CODE => {
                let attr = self.scan_text_after("attr")?;
                let action = self.scan_action()?;
                let count = if self.scan_keyword("count")? {
                    self.scan_int()?;
                    self.cur_val
                } else {
                    0
                };
                let title = self.scan_pdf_text()?;
                let object = self.pdf.new_object(Object::Outline(Arc::new(Outline {
                    attr,
                    action,
                    count,
                    title,
                    level: None,
                })));
                self.pdf.outlines.push(object);
            }
            PDF_INFO_CODE | PDF_NAMES_CODE | PDF_TRAILER_CODE => {
                let text = self.scan_pdf_text()?;
                let target = match code {
                    PDF_INFO_CODE => &mut self.pdf.info,
                    PDF_NAMES_CODE => &mut self.pdf.names,
                    _ => &mut self.pdf.trailer,
                };
                append_line(target, &text);
            }
            PDF_CATALOG_CODE => {
                let text = self.scan_pdf_text()?;
                append_line(&mut self.pdf.catalog, &text);
                if self.scan_keyword("openaction")? {
                    let action = self.scan_action()?;
                    if self.pdf.open_action.is_some() {
                        return self.pdf_error("ext1", "duplicate of openaction");
                    }
                    self.pdf.open_action = Some(action);
                }
            }
            PDF_TRAILER_ID_CODE => self.pdf.trailer_id = Some(self.scan_pdf_text()?),
            PDF_MAP_FILE_CODE | PDF_MAP_LINE_CODE => {
                let text = self.scan_pdf_text()?;
                let text = String::from_utf8_lossy(&text).trim().to_owned();
                let (mode, rest) = match text.chars().next() {
                    Some(mode @ ('+' | '-' | '=')) => (mode, text[1..].trim_start()),
                    _ => (' ', text.as_str()),
                };
                self.change_pdf_map(code == PDF_MAP_FILE_CODE, mode, rest);
            }
            PDF_FONT_ATTR_CODE => {
                self.scan_font_ident()?;
                let font = self.cur_val;
                let attr = self.scan_pdf_text()?;
                self.pdf.font_attrs.insert(font, attr);
            }
            PDF_INCLUDE_CHARS_CODE => {
                self.scan_font_ident()?;
                let font = self.cur_val;
                let chars = self.scan_pdf_text()?;
                let included = self.pdf.included_chars.entry(font).or_default();
                included.extend(chars.iter().copied());
            }
            PDF_NOBUILTIN_TOUNICODE_CODE => {
                self.scan_font_ident()?;
                self.pdf.no_unicode_fonts.insert(self.cur_val);
            }
            PDF_GLYPH_TO_UNICODE_CODE => {
                let glyph = self.scan_pdf_text()?;
                let value = self.scan_pdf_text()?;
                let text = |bytes: &Bytes| String::from_utf8_lossy(bytes).trim().to_owned();
                let (glyph, value) = (text(&glyph), text(&value));
                let place = "ToUnicode: ";
                match Self::check_unicode(&value) {
                    Ok(()) => {
                        Arc::make_mut(&mut self.pdf.glyph_to_unicode).insert(glyph, value);
                    }
                    Err(Some(code)) => self.program_warning(
                        &format!("{place}value out of range [0,10FFFF]: {code:X}"),
                        ": ",
                    ),
                    Err(None) => self.program_warning(
                        &format!("{place}invalid parameter(s): `{glyph}' => `{value}'"),
                        ": ",
                    ),
                }
            }
            _ => return self.confusion("ext1"),
        }
        Ok(())
    }

    /// Checks the value of `\pdfglyphtounicode`: hexadecimal numbers. The range counts
    /// only for a single one.
    fn check_unicode(value: &str) -> Result<(), Option<u32>> {
        let code = |word: &str| u32::from_str_radix(word, 16).map_err(|_| None);
        let mut words = value.split_ascii_whitespace();
        let first = code(words.next().ok_or(None)?)?;
        let mut single = true;
        for word in words {
            code(word)?;
            single = false;
        }
        if single && first > 0x0010_FFFF {
            return Err(Some(first));
        }
        Ok(())
    }

    /// `\immediate` in front of a command that makes an object: true if the object
    /// goes to the file even if nothing refers to it.
    pub(crate) fn can_be_immediate(code: i32) -> bool {
        matches!(code, PDF_OBJ_CODE | PDF_XFORM_CODE | PDF_XIMAGE_CODE)
    }

    pub(crate) fn finish_immediate_object(&mut self, code: i32) -> R {
        self.begin_pdf_file()?;
        self.check_draft_mode()?;
        self.check_pdf_version()?;
        let object = match code {
            PDF_OBJ_CODE => self.pdf.last_obj,
            PDF_XFORM_CODE => self.pdf.last_xform,
            _ => self.pdf.last_ximage,
        };
        self.pdf.refer(object);
        if code == PDF_XFORM_CODE {
            self.ship_form(object)?;
        }
        if let Some(Object::Image(image)) = self.pdf.object(object) {
            let info = image.info.clone();
            // There is no page that could have the group.
            self.write_image(object, &info, true);
        }
        self.write_raw(object);
        Ok(())
    }

    /// `useobjnum N` or a new number.
    fn scan_object_number(&mut self) -> R<i32> {
        if self.scan_keyword("useobjnum")? {
            self.scan_int()?;
            let number = self.cur_val;
            if matches!(self.pdf.object(number), Some(Object::Reserved)) {
                return Ok(number);
            }
            self.pdf_error("ext1", "invalid object number being ignored")?;
        }
        Ok(self.pdf.new_object(Object::Reserved))
    }

    fn scan_raw_object(&mut self) -> R {
        if self.scan_keyword("reserveobjnum")? {
            self.pdf.last_obj = self.pdf.new_object(Object::Reserved);
            // A space may follow, as after a number.
            return self.scan_optional_space();
        }
        let number = self.scan_object_number()?;
        let stream = if self.scan_keyword("stream")? {
            Some(self.scan_text_after("attr")?.unwrap_or_default())
        } else {
            None
        };
        let is_file = self.scan_keyword("file")?;
        let mut data = self.scan_pdf_text()?;
        let mut source = None;
        if is_file {
            let name = String::from_utf8_lossy(&data).trim().to_owned();
            source = Some(Arc::from(name.as_str()));
            match self.host_file(&name, FileKind::Tex) {
                Some(file) => data = file.data,
                None => {
                    self.pdf_error("ext1", "cannot open file for embedding")?;
                    data = Arc::from([]);
                }
            }
        }
        if let Some(object) = self.pdf.object_mut(number) {
            *object = Object::Raw(Arc::new(RawObject {
                stream,
                data,
                file: source,
            }));
        }
        self.pdf.last_obj = number;
        Ok(())
    }

    fn scan_form(&mut self) -> R {
        let attr = self.scan_text_after("attr")?;
        let resources = self.scan_text_after("resources")?;
        self.scan_register_num()?;
        let n = self.cur_val;
        let list = self.box_(n);
        if list == NULL {
            return self.pdf_error("ext1", "\\pdfxform cannot be used with a void box");
        }
        self.set_box(n, NULL);
        self.pdf.form_count += 1;
        let form = Form {
            name: self.pdf.form_count,
            attr,
            resources,
            list,
            width: self.width(list),
            height: self.height(list),
            depth: self.depth(list),
            origin: (0, 0),
            placed_by_origin: false,
            contents: None,
        };
        self.pdf.last_xform = self.pdf.new_object(Object::Form(Arc::new(form)));
        Ok(())
    }

    fn scan_image(&mut self) -> R {
        self.begin_pdf_file()?;
        let rule = self.scan_rule_size()?;
        let attr = self.scan_text_after("attr")?;
        let mut page = 1;
        if self.scan_text_after("named")?.is_none() && self.scan_keyword("page")? {
            self.scan_int()?;
            page = self.cur_val;
        }
        let color_space = if self.scan_keyword("colorspace")? {
            self.scan_int()?;
            Some(self.cur_val)
        } else {
            None
        };
        let mut page_box = PageBox::from_number(self.int_par(PDF_PAGEBOX_CODE));
        for (name, kind) in [
            ("mediabox", PageBox::Media),
            ("cropbox", PageBox::Crop),
            ("bleedbox", PageBox::Bleed),
            ("trimbox", PageBox::Trim),
            ("artbox", PageBox::Art),
        ] {
            if self.scan_keyword(name)? {
                page_box = Some(kind);
                break;
            }
        }
        if let Some(forced) = PageBox::from_number(self.int_par(PDF_FORCE_PAGEBOX_CODE)) {
            page_box = Some(forced);
        }
        let name = self.scan_pdf_text()?;
        let name = String::from_utf8_lossy(&name)
            .trim()
            .trim_matches('"')
            .to_owned();
        let page_box = page_box.unwrap_or(PageBox::Crop);
        let info = match self.image_info(&name, page, page_box) {
            Ok(info) => info,
            Err(error) => return self.pdf_error("ext1", &format!("file {name}: {error}")),
        };
        let level = self.int_par(PDF_INCLUSION_ERRORLEVEL_CODE);
        let highest = (self.pdf_major_version(), self.pdf_minor_version());
        if info.version > highest && level >= 0 {
            let name = self.program_name();
            let message = format!(
                "(file {}): PDF inclusion: found PDF version <{}.{}>, but at most version \
                 <{}.{}> allowed",
                info.path, info.version.0, info.version.1, highest.0, highest.1
            );
            if level == 0 {
                self.program_warning(&message, " ");
            } else {
                self.print_err("pdfTeX error: ");
                self.print_s(&name);
                self.print_s(" ");
                self.print_s(&message);
                self.help(&["The file is included nevertheless."]);
                self.error()?;
            }
        }
        let (width, height) = self.natural_size(&info);
        let size = scaled_to_rule(rule, width, height);
        self.pdf.image_count += 1;
        self.pdf.last_ximage_pages = info.pages;
        self.pdf.last_ximage_colordepth = info.color_depth;
        let image = Image {
            name: self.pdf.image_count,
            info,
            attr,
            color_space,
            gamma: None,
            width: size.width,
            height: size.height,
            depth: size.depth,
        };
        self.pdf.last_ximage = self.pdf.new_object(Object::Image(Arc::new(image)));
        Ok(())
    }

    pub(crate) fn image_info(
        &mut self,
        name: &str,
        page: i32,
        page_box: PageBox,
    ) -> Result<Arc<ImageInfo>, String> {
        let key = (name.to_owned(), page, page_box as i32);
        let file = self
            .host_file(name, FileKind::Image)
            .ok_or("cannot find image file")?;
        if let Some(info) = self.pdf.images.get(&key)
            && Arc::ptr_eq(&info.data, &file.data)
        {
            return Ok(info.clone());
        }
        let path = Self::shown_path(&file.path).into();
        let mut info = ImageInfo::read(path, file.data, page, page_box)?;
        if info.x_res.max(info.y_res) > 65535 {
            self.print_pdf_warning("(ext1): too large image resolution ignored");
            (info.x_res, info.y_res) = (0, 0);
        }
        let info = Arc::new(info);
        self.pdf.images.insert(key, info.clone());
        Ok(info)
    }

    /// The size of an image without a rule specification.
    fn natural_size(&self, info: &ImageInfo) -> (Scaled, Scaled) {
        if info.kind == ImageKind::Pdf {
            return (big_points(info.width), big_points(info.height));
        }
        let default = match self.int_par(PDF_IMAGE_RESOLUTION_CODE).clamp(0, 65535) {
            0 => 72,
            resolution => resolution,
        };
        let (x, y) = if info.x_res > 0 && info.y_res > 0 {
            (info.x_res, info.y_res)
        } else {
            (default, default)
        };
        let scale =
            |value: f64, res: i32| to_scaled(value * HUNDRED_INCHES / (100.0 * f64::from(res)));
        (scale(info.width, x), scale(info.height, y))
    }

    fn scan_dest(&mut self, origin: u32) -> R {
        if self.scan_keyword("struct")? {
            self.scan_int()?;
        }
        let Some(id) = self.scan_identifier()? else {
            return Ok(());
        };
        let mut size = RuleSize {
            width: NULL_FLAG,
            height: NULL_FLAG,
            depth: NULL_FLAG,
        };
        // Longer names come first.
        let kind = if self.scan_keyword("xyz")? {
            let zoom = if self.scan_keyword("zoom")? {
                self.scan_int()?;
                Some(self.cur_val)
            } else {
                None
            };
            DestKind::Xyz { zoom }
        } else if self.scan_keyword("fitbh")? {
            DestKind::FitBh
        } else if self.scan_keyword("fitbv")? {
            DestKind::FitBv
        } else if self.scan_keyword("fitb")? {
            DestKind::FitB
        } else if self.scan_keyword("fith")? {
            DestKind::FitH
        } else if self.scan_keyword("fitv")? {
            DestKind::FitV
        } else if self.scan_keyword("fitr")? {
            size = self.scan_rule_size()?;
            DestKind::FitR
        } else if self.scan_keyword("fit")? {
            DestKind::Fit
        } else {
            return self.pdf_error("ext1", "destination type missing");
        };
        if !matches!(kind, DestKind::FitR) {
            // A space may follow, as after a number.
            self.scan_optional_space()?;
        }
        // One that was shipped before keeps this node out of the list.
        if self.pdf.dests.contains(&id) {
            self.warn_about_destination(&id);
        } else {
            self.append_pdf_node(PDF_DEST_NODE, size, Spec::Dest { id, kind }, origin);
        }
        Ok(())
    }

    fn scan_color_stack(&mut self) -> R<Option<Spec>> {
        self.scan_int()?;
        let stack = match usize::try_from(self.cur_val) {
            Ok(stack) if stack < self.pdf.color_stacks.len() => stack,
            _ => {
                self.print_err("Unknown color stack number ");
                self.print_int(self.cur_val);
                self.help(&[
                    "Allocate and initialize a color stack with \\\\pdfcolorstackinit.",
                    "I'll use default color stack 0 here.",
                    "Proceed, with fingers crossed.",
                ]);
                self.error()?;
                0
            }
        };
        let action = if self.scan_keyword("set")? {
            StackAction::Set
        } else if self.scan_keyword("push")? {
            StackAction::Push
        } else if self.scan_keyword("pop")? {
            StackAction::Pop
        } else if self.scan_keyword("current")? {
            StackAction::Current
        } else {
            self.print_err("Color stack action is missing");
            self.help(&[
                "The expected actions for \\pdfcolorstack:",
                "    set, push, pop, current",
                "I'll ignore the color stack command.",
            ]);
            self.error()?;
            return Ok(None);
        };
        let data = match action {
            StackAction::Set | StackAction::Push => self.scan_pdf_text()?,
            StackAction::Pop | StackAction::Current => Arc::from([]),
        };
        Ok(Some(Spec::ColorStack {
            stack,
            action,
            data,
        }))
    }

    // --- printing ------------------------------------------------------------------

    /// The part of `display_whatsit` for these nodes.
    pub(crate) fn print_pdf_whatsit(&mut self, p: Ptr) {
        let subtype = self.subtype(p);
        let name = extended_name(self.config.program, EXTENSION, subtype).unwrap_or("pdfwhatsit");
        self.print_esc(name);
        if matches!(subtype, PDF_REFXFORM_NODE | PDF_REFXIMAGE_NODE) {
            self.print_char(i32::from(b'('));
            self.print_scaled(self.height(p));
            self.print_char(i32::from(b'+'));
            self.print_scaled(self.depth(p));
            self.print_s(")x");
            self.print_scaled(self.width(p));
            return;
        }
        let show_mode = |mode: LiteralMode| match mode {
            LiteralMode::SetOrigin => "",
            LiteralMode::Page => " page",
            LiteralMode::Direct => " direct",
        };
        match self.pdf.specs.get(self.spec_index(p)).cloned() {
            #[cfg(feature = "opentype")]
            Some(Spec::Picture { path, .. }) => {
                self.print_s(" \"");
                self.print_bytes(path.as_bytes());
                self.print_s("\"");
            }
            Some(Spec::Literal { mode, data }) => {
                self.print_s(show_mode(mode));
                self.print_braced(&data);
            }
            Some(Spec::LateLiteral { mode, tokens }) => {
                self.print_s(" shipout");
                self.print_s(show_mode(mode));
                self.print_mark(tokens);
            }
            Some(Spec::ColorStack {
                stack,
                action,
                data,
            }) => {
                self.print_char(i32::from(b' '));
                self.print_int(stack as i32);
                let (word, has_data) = match action {
                    StackAction::Set => (" set ", true),
                    StackAction::Push => (" push ", true),
                    StackAction::Pop => (" pop", false),
                    StackAction::Current => (" current", false),
                };
                self.print_s(word);
                if has_data {
                    self.print_braced(&data);
                }
            }
            Some(Spec::SetMatrix(data)) => self.print_braced(&data),
            Some(Spec::Annotation { data, .. }) => {
                self.print_rule_size(p);
                self.print_braced(&data);
            }
            Some(Spec::Link { attr, action, .. }) => {
                self.print_rule_size(p);
                if let Some(attr) = attr {
                    self.print_s(" attr");
                    self.print_braced(&attr);
                }
                self.print_s(" action");
                self.print_action(&action);
            }
            Some(Spec::Dest { id, kind }) => {
                self.print_identifier(&id);
                self.print_char(i32::from(b' '));
                let (word, zoom) = match kind {
                    DestKind::Xyz { zoom } => ("xyz", zoom),
                    DestKind::FitBh => ("fitbh", None),
                    DestKind::FitBv => ("fitbv", None),
                    DestKind::FitB => ("fitb", None),
                    DestKind::FitH => ("fith", None),
                    DestKind::FitV => ("fitv", None),
                    DestKind::FitR => ("fitr", None),
                    DestKind::Fit | DestKind::Object(_) => ("fit", None),
                };
                self.print_s(word);
                if let Some(zoom) = zoom {
                    self.print_s(" zoom");
                    self.print_int(zoom);
                }
                if kind == DestKind::FitR {
                    self.print_rule_size(p);
                }
            }
            Some(Spec::Object(object)) => {
                if subtype == PDF_REFOBJ_NODE
                    && let Some(Object::Raw(raw)) = self.pdf.object(object).cloned()
                {
                    self.print_raw_object(&raw);
                }
            }
            Some(Spec::Thread { attr, id }) => {
                self.print_rule_size(p);
                if let Some(attr) = attr {
                    self.print_s(" attr");
                    self.print_braced(&attr);
                }
                self.print_identifier(&id);
            }
            Some(Spec::SnapY(width, parts)) => {
                self.print_char(i32::from(b' '));
                self.print_scaled(width);
                for (word, (value, order)) in [" plus ", " minus "].into_iter().zip(parts) {
                    if value != 0 {
                        self.print_s(word);
                        self.print_glue(value, order, "");
                    }
                }
                // How far the last page has moved.
                self.print_s(" 0.0");
            }
            Some(Spec::SnapYComp(ratio)) => {
                self.print_char(i32::from(b' '));
                self.print_int(ratio);
            }
            None => {}
        }
    }

    fn print_raw_object(&mut self, raw: &RawObject) {
        if let Some(attr) = &raw.stream {
            if !attr.is_empty() {
                self.print_s(" attr");
                self.print_braced(attr);
            }
            self.print_s(" stream");
        }
        match &raw.file {
            Some(name) => {
                self.print_s(" file");
                self.print_braced(name.as_bytes());
            }
            None => self.print_braced(&raw.data),
        }
    }

    fn print_braced(&mut self, data: &[u8]) {
        self.print_char(i32::from(b'{'));
        for &byte in data {
            self.print(i32::from(byte));
        }
        self.print_char(i32::from(b'}'));
    }

    fn print_rule_size(&mut self, p: Ptr) {
        self.print_char(i32::from(b'('));
        self.print_rule_dimen(self.height(p));
        self.print_char(i32::from(b'+'));
        self.print_rule_dimen(self.depth(p));
        self.print_s(")x");
        self.print_rule_dimen(self.width(p));
    }

    fn print_identifier(&mut self, id: &DestId) {
        match id {
            DestId::Name(name) => {
                self.print_s(" name");
                self.print_braced(name);
            }
            DestId::Number(number) => {
                self.print_s(" num");
                self.print_int(*number);
            }
        }
    }

    fn print_action(&mut self, action: &Action) {
        match action {
            Action::User(data) => {
                self.print_s(" user");
                self.print_braced(data);
            }
            Action::Goto {
                file,
                target,
                new_window: _,
            } => {
                if let Some(file) = file {
                    self.print_s(" file");
                    self.print_braced(file);
                }
                match target {
                    Target::Page(page, view) => {
                        self.print_s(" page");
                        self.print_int(*page);
                        self.print_braced(view);
                    }
                    Target::Dest(id) => {
                        self.print_s(" goto");
                        self.print_identifier(id);
                    }
                }
            }
            Action::Thread { file, id } => {
                if let Some(file) = file {
                    self.print_s(" file");
                    self.print_braced(file);
                }
                self.print_s(" thread");
                self.print_identifier(id);
            }
        }
    }
}

fn append_line(target: &mut Vec<u8>, text: &[u8]) {
    if !target.is_empty() {
        target.push(b'\n');
    }
    target.extend_from_slice(text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_dimensions_keep_the_proportions() {
        let rule = |width, height, depth| RuleSize {
            width,
            height,
            depth,
        };
        let running = NULL_FLAG;
        let fit = |size| scaled_to_rule(size, 200, 100);
        assert_eq!(fit(rule(running, running, running)), rule(200, 100, 0));
        assert_eq!(fit(rule(50, running, running)), rule(50, 25, 0));
        assert_eq!(fit(rule(50, running, 5)), rule(50, 20, 5));
        assert_eq!(fit(rule(running, 30, 20)), rule(100, 30, 20));
        assert_eq!(fit(rule(7, 8, 9)), rule(7, 8, 9));
    }
}
