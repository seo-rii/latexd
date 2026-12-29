//! XeTeX's pictures occupy a box before the driver sees the image special.

use std::sync::Arc;

use super::figures::natural_size;
use super::transform::rotation;
use crate::constants::*;
use crate::pdf::image::{ImageInfo, ImageKind, PageBox, png_chunks};
use crate::pdf::page::Bytes;
use crate::pdfstate::{RuleSize, Spec};
use crate::state::*;
use crate::xetexcodes::XETEX_PDF_FILE;

const BOXES: [(&str, PageBox); 5] = [
    ("media", PageBox::Media),
    ("crop", PageBox::Crop),
    ("bleed", PageBox::Bleed),
    ("trim", PageBox::Trim),
    ("art", PageBox::Art),
];

const PT_PER_BP: f64 = 72.27 / 72.0;

/// PNG metre units precede the rounding to integral dots per inch.
pub(super) fn png_size(info: &ImageInfo) -> Option<(f64, f64)> {
    if info.kind == ImageKind::Png {
        for (kind, body) in png_chunks(&info.data).take_while(|(kind, _)| *kind != b"IDAT") {
            if kind == b"pHYs" && body.get(8) == Some(&1) {
                let x = u32::from_be_bytes(body[..4].try_into().unwrap());
                let y = u32::from_be_bytes(body[4..8].try_into().unwrap());
                if x > 0 && y > 0 {
                    let size = |n, ppm| n * 72.0 / (f64::from(ppm) * 0.0254);
                    return Some((size(info.width, x), size(info.height, y)));
                }
            }
        }
    }
    None
}

/// The matrix applies to the original picture, but dimensions after a rotation
/// refer to the new axis-aligned rectangle. Coordinates are in TeX points.
#[derive(Default)]
struct Picture {
    bounds: [f64; 4],
    matrix: [f64; 4],
    width: Option<f64>,
    height: Option<f64>,
}

impl Picture {
    fn new(info: &ImageInfo) -> Self {
        let (x, y, width, height) = if info.kind == ImageKind::Pdf {
            (info.bbox[0], info.bbox[1], info.width, info.height)
        } else {
            let (width, height) = natural_size(info);
            (0.0, 0.0, width, height)
        };
        // The importer stores the origin and size as single precision values.
        // Rounding the corners separately can change the last scaled point.
        let [x, y, w, h] = [x, y, width, height].map(|bp| (bp * PT_PER_BP) as f32);
        Self {
            bounds: [x, y, x + w, y + h].map(f64::from),
            matrix: [1., 0., 0., 1.],
            width: None,
            height: None,
        }
    }

    fn scale(&mut self, sx: f64, sy: f64) {
        if self.width.is_some() || self.height.is_some() {
            return;
        }
        let [x, y, u, v] = self.bounds;
        let (x, y, u, v) = (x * sx, y * sy, u * sx, v * sy);
        self.bounds = [x.min(u), y.min(v), x.max(u), y.max(v)].map(|n| f64::from(n as f32));
        let [a, b, c, d] = self.matrix;
        self.matrix = [a * sx, b * sy, c * sx, d * sy];
    }

    fn resize(&mut self) {
        let [x, y, u, v] = self.bounds;
        let sx = self.width.take().filter(|_| u > x).map(|w| w / (u - x));
        let sy = self.height.take().filter(|_| v > y).map(|h| h / (v - y));
        if let Some(scale) = sx.or(sy) {
            self.scale(sx.unwrap_or(scale), sy.unwrap_or(scale));
        }
    }

    fn rotate(&mut self, angle: f64) {
        self.resize();
        let [cos, sin, ..] = rotation(angle);
        let [x, y, u, v] = self.bounds;
        let (left, right) = (cos * x, cos * u);
        let (bottom, top) = (sin * y, sin * v);
        let (low, high) = (sin * x, sin * u);
        let (down, up) = (cos * y, cos * v);
        self.bounds = [
            left.min(right) - bottom.max(top),
            low.min(high) + down.min(up),
            left.max(right) - bottom.min(top),
            low.max(high) + down.max(up),
        ]
        .map(|n| f64::from(n as f32));
        let [a, b, c, d] = self.matrix;
        self.matrix = [
            cos * a - sin * b,
            sin * a + cos * b,
            cos * c - sin * d,
            sin * c + cos * d,
        ];
    }

    fn finish(mut self) -> (RuleSize, [i32; 6]) {
        self.resize();
        // XeTeX adds half a unit even for negative numbers, then truncates.
        // Translation back to the origin uses whole points.
        let fixed = |n: f64| (n * f64::from(UNITY) + 0.5) as i32;
        let [x, y, u, v] = self.bounds;
        let size = RuleSize {
            width: fixed(u - x),
            height: fixed(v - y),
            depth: 0,
        };
        let [a, b, c, d] = self.matrix;
        let matrix = [a, b, c, d, -x.trunc() / PT_PER_BP, -y.trunc() / PT_PER_BP];
        (size, matrix.map(fixed))
    }
}

impl Engine {
    pub(crate) fn scan_pdf_page_count(&mut self) -> R<i32> {
        self.scan_file_name()?;
        self.pack_cur_name();
        let name = self.name_of_file.clone();
        Ok(self
            .image_info(&name, 1, PageBox::Crop)
            .ok()
            .filter(|info| info.kind == ImageKind::Pdf)
            .map_or(0, |info| info.pages))
    }

    fn picture_info(
        &mut self,
        name: &str,
        pdf: bool,
        page: i32,
        page_box: PageBox,
    ) -> Option<Arc<ImageInfo>> {
        let info = self.image_info(name, 1, page_box).ok()?;
        if (info.kind == ImageKind::Pdf) != pdf {
            return None;
        }
        // The node's dimensions use a valid page. The driver still receives
        // the original number, including zero and negative indices.
        let page = if page < 0 {
            info.pages + page + 1
        } else {
            page
        };
        let page = page.clamp(1, info.pages);
        if page == 1 {
            Some(info)
        } else {
            self.image_info(name, page, page_box).ok()
        }
    }

    pub(crate) fn scan_picture(&mut self, code: i32) -> R {
        let origin = self.cur_org;
        self.scan_file_name()?;
        self.pack_cur_name();
        let name = self.name_of_file.clone();
        let pdf = code == XETEX_PDF_FILE;
        let mut page = 0;
        let mut chosen = None;
        if pdf {
            if self.scan_keyword("page")? {
                self.scan_int()?;
                page = self.cur_val;
            }
            for (keyword, which) in BOXES {
                if self.scan_keyword(keyword)? {
                    chosen = Some((keyword, which));
                    break;
                }
            }
        }
        let page_box = chosen.map_or(PageBox::Crop, |(_, which)| which);
        let info = self.picture_info(&name, pdf, page, page_box);
        // Consume the options even on a missing or unrecognized file.
        let mut picture = info.as_deref().map(Picture::new).unwrap_or_default();
        loop {
            if self.scan_keyword("width")? {
                picture.width = self.picture_dimension()?.or(picture.width);
            } else if self.scan_keyword("height")? {
                picture.height = self.picture_dimension()?.or(picture.height);
            } else if self.scan_keyword("scaled")? {
                let scale = self.picture_scale()?;
                picture.scale(scale, scale);
            } else if self.scan_keyword("xscaled")? {
                picture.scale(self.picture_scale()?, 1.0);
            } else if self.scan_keyword("yscaled")? {
                picture.scale(1.0, self.picture_scale()?);
            } else if self.scan_keyword("rotated")? {
                picture.rotate(self.picture_angle()?);
            } else {
                break;
            }
        }
        let Some(info) = info else {
            self.print_err("Unable to load picture or PDF file '");
            self.print_bytes(name.as_bytes());
            self.print_s("'");
            self.help(&[
                "The requested image couldn't be read because",
                "it was not a recognized image format.",
            ]);
            return self.error();
        };
        let (size, matrix) = picture.finish();
        let path = info.path.clone();
        let special = self.picture_special(&path, matrix, page, chosen.map(|(name, _)| name));
        self.append_pdf_node(code, size, Spec::Picture { path, special }, origin);
        Ok(())
    }

    fn picture_dimension(&mut self) -> R<Option<f64>> {
        self.scan_normal_dimen()?;
        if self.cur_val > 0 {
            return Ok(Some(f64::from(self.cur_val) / f64::from(UNITY)));
        }
        self.print_err("Improper image size (");
        self.print_scaled(self.cur_val);
        self.print_s("pt) will be ignored");
        self.help(&[
            "I can't scale images to zero or negative sizes,",
            "so I'm ignoring this.",
        ]);
        self.error()?;
        Ok(None)
    }

    fn picture_scale(&mut self) -> R<f64> {
        self.scan_int()?;
        Ok(f64::from(self.cur_val) / 1000.)
    }

    fn picture_angle(&mut self) -> R<f64> {
        let negative = self.scan_signs()?;
        self.back_input()?;
        let decimal = |tok| matches!(tok, POINT_TOKEN | CONTINENTAL_POINT_TOKEN);
        let mut angle = if decimal(self.cur_tok) {
            self.radix = 10;
            0.0
        } else {
            self.scan_int()?;
            f64::from(self.cur_val)
        };
        if self.radix == 10 && decimal(self.cur_tok) {
            angle += f64::from(self.scan_decimal_fraction()?) / f64::from(UNITY);
        }
        Ok(if negative { -angle } else { angle })
    }

    fn picture_special(
        &mut self,
        path: &str,
        matrix: [i32; 6],
        page: i32,
        page_box: Option<&str>,
    ) -> Bytes {
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        let start = self.pool_ptr;
        self.print_s("pdf:image matrix");
        for value in matrix {
            self.print_s(" ");
            self.print_scaled(value);
        }
        self.print_s(" page ");
        self.print_int(page);
        if let Some(which) = page_box {
            self.print_s(" pagebox ");
            self.print_s(which);
            self.print_s("box");
        }
        self.print_s(" (");
        for ch in path.chars() {
            if matches!(ch, '(' | ')' | '\\') {
                self.print_s("\\");
            }
            self.print_char(ch as i32);
        }
        self.print_s(")");
        self.selector = old_setting;
        let bytes = (start..self.pool_ptr)
            .map(|k| self.str_pool.get(k))
            .collect();
        self.pool_ptr = start;
        bytes
    }

    pub(crate) fn ship_picture(&mut self, p: Ptr, special: Bytes) {
        self.synch_h();
        self.synch_v();
        if self.pdf.shipping {
            return self.execute_special(&special, self.origin(p));
        }
        if let Ok(length) = u8::try_from(special.len()) {
            self.dvi_out(XXX1);
            self.dvi_out(i32::from(length));
        } else {
            self.dvi_out(XXX4);
            self.dvi_four(special.len() as i32);
        }
        for &byte in special.iter() {
            self.dvi_out(i32::from(byte));
        }
    }
}
