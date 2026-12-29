//! Pictures from files and forms: `pdf:image`, `pdf:bxobj` and `pdf:uxobj`.

use std::sync::Arc;

use super::annotations::OpenArea;
use super::transform::Placement;
use super::value::{Dict, Reader};
use super::{Frame, Outcome, Point, SpecialResult};
use crate::pdf::image::{ImageInfo, ImageKind, PageBox};
use crate::pdf::output::{bp, sp};
use crate::pdf::page::{Bytes, Page, PageOp};
use crate::pdf::writer::number;
use crate::pdfstate::{Form, Image, Matrix, Object};
use crate::state::Engine;

/// The number of an image from a file, by path, page, page box and additional entries.
pub(super) type PictureKey = (String, i32, i32, Bytes);

/// The state outside of an open form.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Capture {
    object: i32,
    /// Where the reference point of the form is on the page.
    at: Point,
    /// Lower left and upper right corner of the form from its reference point.
    corners: [i32; 4],
    page: Page,
    frame: Frame,
    link: Option<Box<OpenArea>>,
    saved: usize,
}

/// A rectangle in PDF units: the lower left corner and the size.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Where a picture goes before the transformation, and the area that is visible.
fn picture_area(info: &ImageInfo, natural: (f64, f64), options: &Placement) -> (Area, Area) {
    let is_page = info.kind == ImageKind::Pdf;
    let (width, height, corner) = match options.bbox {
        Some([llx, lly, urx, ury]) => (urx - llx, ury - lly, (llx, lly)),
        None => (natural.0, natural.1, (0.0, 0.0)),
    };
    let depth = options.depth.unwrap_or(0.0);
    let scale = |wanted: f64, size: f64| if size == 0.0 { 1.0 } else { wanted / size };
    let total = options.height.unwrap_or(0.0) + depth;
    let vertical = options
        .height
        .or(options.depth)
        .map(|_| scale(total, height));
    let horizontal = options.width.map(|wanted| scale(wanted, width));
    let (sx, sy) = match (horizontal, vertical) {
        // The driver sizes a bitmap to its bounding box in this case.
        (None, None) if !is_page => (scale(width, natural.0), scale(height, natural.1)),
        (None, None) => (1.0, 1.0),
        (one, other) => {
            let any = one.or(other).unwrap_or(1.0);
            (one.unwrap_or(any), other.unwrap_or(any))
        }
    };
    // The origin of the coordinates of a page stays at the current point.
    let origin = if is_page {
        (info.bbox[0], info.bbox[1])
    } else {
        (0.0, 0.0)
    };
    let picture = Area {
        x: (origin.0 - corner.0) * sx,
        y: (origin.1 - corner.1) * sy - depth,
        width: natural.0 * sx,
        height: natural.1 * sy,
    };
    let visible = Area {
        x: 0.0,
        y: -depth,
        width: width * sx,
        height: height * sy,
    };
    (picture, visible)
}

/// The size of a picture in PDF units.
pub(crate) fn natural_size(info: &ImageInfo) -> (f64, f64) {
    #[cfg(feature = "opentype")]
    if let Some(size) = super::pictures::png_size(info) {
        return size;
    }
    let scale = |size: f64, resolution: i32| match resolution {
        ..=0 => size,
        resolution => size * 72.0 / f64::from(resolution),
    };
    (
        scale(info.width, info.x_res),
        scale(info.height, info.y_res),
    )
}

#[cfg(feature = "opentype")]
impl Image {
    /// The XDV driver retains natural sizes in PDF units and rounds only
    /// the translation to a thousandth. Even a fraction of a scaled point
    /// across a pixel boundary can add a row or column to a bitmap.
    pub(crate) fn xdv_placement(&self, x: f64, y: f64, width: i32, height: i32) -> Matrix {
        let (w, h) = natural_size(&self.info);
        let w = if width == self.width { w } else { bp(width) };
        let h = if height == self.height { h } else { bp(height) };
        let mut matrix = self.info.placement(x, y, w, h);
        for offset in &mut matrix[4..] {
            *offset = (*offset * 1000.0).round() / 1000.0;
        }
        matrix
    }
}

impl Engine {
    // --- pictures ----------------------------------------------------------------------

    /// `pdf:image @name width 5cm page 2 (file) <<...>>`
    pub(super) fn image_special(&mut self, reader: &mut Reader) -> Outcome {
        let name = reader.object_name();
        let options = Placement::read(reader)?;
        let file = reader.value().and_then(|file| file.decoded());
        let file = file.ok_or("the name of the file is missing")?;
        let attr = if reader.is_empty() {
            Dict::default()
        } else {
            self.plain_dict(reader)?
        };
        let path = String::from_utf8_lossy(&file).into_owned();
        let object = self.picture_object(&path, options.page, options.page_box, attr)?;
        if let Some(name) = name {
            // The name may have been used already.
            let known = self.pdf.special.names.contains_key(&name);
            let place = if known {
                self.define_name(&name)?
            } else {
                object
            };
            if place != object
                && let Some(image) = self.pdf.object(object).cloned()
            {
                self.set_object(place, image);
            }
            self.set_name(&name, place, true);
        }
        if !options.hide {
            self.place_picture(object, &options);
        }
        Ok(())
    }

    /// The object of a picture from a file. A file that is used again has only one.
    pub(crate) fn picture_object(
        &mut self,
        path: &str,
        page: i32,
        page_box: Option<PageBox>,
        attr: Dict,
    ) -> SpecialResult<i32> {
        let page_box = page_box.unwrap_or(PageBox::Crop);
        let failed = |error: String| format!("{path}: {error}");
        let mut info = self
            .image_info(path, page.max(1), page_box)
            .map_err(failed)?;
        if page < 0 {
            let last = (info.pages + 1 + page).max(1);
            info = self.image_info(path, last, page_box).map_err(failed)?;
        }
        let attr: Bytes = attr.entries().into();
        let key = (path.to_owned(), info.page, page_box as i32, attr.clone());
        if let Some(&object) = self.pdf.special.pictures.get(&key)
            && let Some(Object::Image(image)) = self.pdf.object(object)
            && Arc::ptr_eq(&image.info, &info)
        {
            return Ok(object);
        }
        let (width, height) = natural_size(&info);
        self.pdf.image_count += 1;
        let object = self.pdf.new_object(Object::Image(Arc::new(Image {
            name: self.pdf.image_count,
            info,
            attr: Some(attr).filter(|attr| !attr.is_empty()),
            color_space: None,
            width: sp(width),
            height: sp(height),
            depth: 0,
            gamma: None,
        })));
        Arc::make_mut(&mut self.pdf.special.pictures).insert(key, object);
        Ok(object)
    }

    /// Shows a picture at the current point.
    pub(crate) fn place_picture(&mut self, object: i32, options: &Placement) {
        let Some(Object::Image(image)) = self.pdf.object(object) else {
            return;
        };
        let info = image.info.clone();
        let (picture, visible) = picture_area(&info, natural_size(&info), options);
        let clip = options.bbox.is_some() && options.clip != Some(false);
        self.place_area(object, picture, clip.then_some(visible), options.matrix());
    }

    /// Shows an object in an area relative to the current point.
    fn place_area(&mut self, object: i32, area: Area, clip: Option<Area>, matrix: Matrix) {
        let [a, b, c, d, e, f] = matrix;
        let only_scaled = b == 0.0 && c == 0.0 && a > 0.0 && d > 0.0;
        let is_image = matches!(self.pdf.object(object), Some(Object::Image(_)));
        if only_scaled && clip.is_none() && (is_image || (a, d) == (1.0, 1.0)) {
            let area = Area {
                x: a * area.x + e,
                y: d * area.y + f,
                width: a * area.width,
                height: d * area.height,
            };
            return self.push_object(object, area);
        }
        self.save_graphics();
        self.transform(matrix);
        if let Some(clip) = clip {
            let corners = [clip.x, clip.y, clip.width, clip.height];
            let corners = corners.map(|value| number(value, 5)).join(" ");
            self.code_here(format!("{corners} re W n").as_bytes());
        }
        self.push_object(object, area);
        // The state was saved here.
        let _ = self.restore_graphics();
    }

    fn push_object(&mut self, object: i32, area: Area) {
        let (h, v) = self.current_point();
        self.pdf.page.ops.push(PageOp::Object {
            object,
            h: h.wrapping_add(sp(area.x)),
            v: v.wrapping_sub(sp(area.y)),
            width: sp(area.width),
            height: sp(area.height),
            origin: self.pdf.special.page.origin,
        });
    }

    // --- forms -------------------------------------------------------------------------

    /// `pdf:bxobj @name width 5cm height 1cm`: what follows until `pdf:exobj` becomes a
    /// form and is not shown.
    pub(super) fn begin_form(&mut self, reader: &mut Reader) -> Outcome {
        let name = reader.object_name().ok_or("the name is missing")?;
        let options = Placement::read(reader)?;
        let object = self.define_name(&name)?;
        self.collect_link_area();
        let area = options.area(0, 0);
        let empty = Page {
            width: self.pdf.page.width,
            height: self.pdf.page.height,
            ..Page::default()
        };
        let capture = Capture {
            object,
            at: self.current_point(),
            corners: [area.left, -area.bottom, area.right, -area.top],
            page: std::mem::replace(&mut self.pdf.page, empty),
            frame: std::mem::take(&mut self.pdf.special.page.frame),
            link: self.pdf.special.link.take(),
            saved: self.pdf.special.page.saved.len(),
        };
        self.pdf.special.page.forms.push(capture);
        self.show_color();
        Ok(())
    }

    /// `pdf:exobj <<...>>`
    pub(super) fn end_form(&mut self, reader: &mut Reader) -> Outcome {
        let attr = if reader.is_empty() {
            Dict::default()
        } else {
            self.plain_dict(reader)?
        };
        self.finish_form(attr)?;
        self.show_color();
        Ok(())
    }

    pub(super) fn finish_form(&mut self, attr: Dict) -> Outcome {
        let open = self.pdf.special.page.forms.last().map(|form| form.saved);
        let saved = open.ok_or("no form is open")?;
        while self.pdf.special.page.saved.len() > saved {
            self.restore_graphics()?;
        }
        if self.pdf.special.link.is_some() {
            self.end_link_area()?;
        }
        let Some(capture) = self.pdf.special.page.forms.pop() else {
            return Ok(());
        };
        let mut contents = std::mem::replace(&mut self.pdf.page, capture.page);
        self.store_resources(&mut contents);
        self.pdf.special.page.frame = capture.frame;
        self.pdf.special.link = capture.link;
        self.skip_link_area();
        // They belong to the page.
        self.pdf.page.annotations.append(&mut contents.annotations);
        self.pdf.page.dests.append(&mut contents.dests);

        let [left, bottom, right, top] = capture.corners;
        let shift = (
            capture.at.0.wrapping_add(left),
            capture.at.1.wrapping_sub(top),
        );
        contents.shift(shift.0.wrapping_neg(), shift.1.wrapping_neg());
        contents.width = right.wrapping_sub(left);
        contents.height = top.wrapping_sub(bottom);
        self.pdf.form_count += 1;
        let form = Form {
            name: self.pdf.form_count,
            attr: Some(attr.entries().into()),
            resources: None,
            list: crate::constants::NULL,
            width: contents.width,
            height: contents.height,
            depth: 0,
            origin: (left.wrapping_neg(), bottom.wrapping_neg()),
            placed_by_origin: self.pdf.special.used_early.contains(&capture.object),
            contents: Some(Arc::new(contents)),
        };
        self.set_object(capture.object, Object::Form(Arc::new(form)));
        Ok(())
    }

    /// `pdf:uxobj @name scale 2`
    pub(super) fn use_form(&mut self, reader: &mut Reader) -> Outcome {
        let name = reader.object_name().ok_or("the name is missing")?;
        let options = Placement::read(reader)?;
        let object = self.object_of(&name);
        match self.pdf.object(object) {
            Some(Object::Image(_)) => self.place_picture(object, &options),
            Some(Object::Form(form)) => {
                let (width, total) = (bp(form.width), bp(form.height + form.depth));
                let (origin, by_origin) = (form.origin, form.placed_by_origin);
                let (sx, sy) = options.form_scale(width, total);
                let depth = options.depth.unwrap_or(0.0);
                let [a, b, c, d, e, f] = options.matrix();
                let matrix = [a * sx, b * sx, c * sy, d * sy, e - c * depth, f - d * depth];
                let corner = if by_origin { (0, 0) } else { origin };
                let area = Area {
                    x: -bp(corner.0),
                    y: -bp(corner.1),
                    width,
                    height: total,
                };
                self.place_area(object, area, None, matrix);
            }
            Some(Object::Reserved) => {
                // Its size is not known yet.
                let used = &mut self.pdf.special.used_early;
                if !used.contains(&object) {
                    used.push(object);
                }
                let area = Area {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                };
                self.place_area(object, area, None, options.matrix());
            }
            _ => return Err("this is neither a form nor a picture".into()),
        }
        Ok(())
    }
}

impl Placement {
    /// The scales that give a form the wanted size.
    fn form_scale(&self, width: f64, total: f64) -> (f64, f64) {
        let scale = |wanted: f64, size: f64| if size == 0.0 { 1.0 } else { wanted / size };
        let wanted = self.height.unwrap_or(0.0) + self.depth.unwrap_or(0.0);
        let vertical = self.height.or(self.depth).map(|_| scale(wanted, total));
        let horizontal = self.width.map(|wanted| scale(wanted, width));
        let any = horizontal.or(vertical).unwrap_or(1.0);
        (horizontal.unwrap_or(any), vertical.unwrap_or(any))
    }
}
