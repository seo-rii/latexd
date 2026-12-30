//! Names pages by what they look like, so that a preview can keep the pages that
//! an edit has not changed.
//!
//! Two pages with the same digest give the same picture and links. Numbers of
//! objects and source positions are not part of it, because an edit on an earlier
//! page changes them everywhere.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::output::{Document, destination_views};
use super::page::{DestId, DestKind, Page, PageOp};
use crate::md5::{hex, md5};
use crate::pdfstate::{Action, Object, Spec, Target};

pub struct PageDigests<'a> {
    document: &'a Document<'a>,
    /// What all pages depend on.
    common: [u8; 16],
    /// Page index and view of each destination.
    dests: BTreeMap<DestId, (usize, String)>,
    images: HashMap<usize, [u8; 16]>,
    #[cfg(feature = "opentype")]
    native_faces: HashMap<usize, [u8; 16]>,
}

/// The description of one page. Each part has a tag or a length before it.
#[derive(Default)]
struct Description {
    data: Vec<u8>,
    /// Objects in the order in which the page refers to them.
    seen: HashMap<i32, u32>,
    waiting: Vec<i32>,
}

impl Description {
    fn number(&mut self, value: i32) {
        self.data.extend_from_slice(&value.to_le_bytes());
    }

    fn numbers<const N: usize>(&mut self, values: [i32; N]) {
        for value in values {
            self.number(value);
        }
    }

    fn plain(&mut self, data: &[u8]) {
        self.number(data.len() as i32);
        self.data.extend_from_slice(data);
    }

    fn object(&mut self, object: i32) {
        let next = self.seen.len() as u32;
        let index = *self.seen.entry(object).or_insert_with(|| {
            self.waiting.push(object);
            next
        });
        self.number(index as i32);
    }

    /// PDF code: `12 0 R` is replaced by the object itself.
    fn code(&mut self, code: &[u8]) {
        let mut rest = code;
        while let Some(at) = rest.windows(4).position(|window| window == b" 0 R") {
            let digits = rest[..at]
                .iter()
                .rev()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            let object = std::str::from_utf8(&rest[at - digits..at])
                .ok()
                .and_then(|text| text.parse().ok());
            match object {
                Some(object) => {
                    self.plain(&rest[..at - digits]);
                    self.object(object);
                }
                None => self.plain(&rest[..at + 4]),
            }
            rest = &rest[at + 4..];
        }
        self.plain(rest);
    }

    fn optional_code(&mut self, code: Option<&[u8]>) {
        self.data.push(u8::from(code.is_some()));
        self.code(code.unwrap_or_default());
    }
}

impl<'a> PageDigests<'a> {
    pub fn new(document: &'a Document<'a>) -> Self {
        let state = document.state;
        let mut common = format!(
            "{:?} {} {} {:?}",
            state.map_changes,
            document.params.decimal_digits,
            document.params.to_unicode,
            document.params.pages_attr,
        );
        if let Some(job) = &state.job_map
            && (job.suppress_default || !job.map.changes.is_empty())
        {
            common.push_str(&format!(" {} {:?}", job.suppress_default, job.map.changes));
        }
        Self {
            document,
            common: md5(common.as_bytes()),
            dests: destination_views(state),
            images: HashMap::new(),
            #[cfg(feature = "opentype")]
            native_faces: HashMap::new(),
        }
    }

    /// 32 hexadecimal digits for the page with this index.
    pub fn digest(&mut self, index: usize) -> String {
        let mut out = Description::default();
        out.data.extend_from_slice(&self.common);
        if let Some(page) = self.document.state.pages.get(index).cloned() {
            self.page(&mut out, &page, Some(index));
        }
        while let Some(object) = out.waiting.pop() {
            self.object(&mut out, object);
        }
        hex(&md5(&out.data)).to_lowercase()
    }

    fn page(&mut self, out: &mut Description, page: &Page, index: Option<usize>) {
        out.numbers([page.width, page.height]);
        // A negative value here cannot be the operation count. Preserve the
        // existing digest of every page at normal magnification.
        if let Some(mag) = page.mag {
            out.number(-mag);
        }
        out.number(page.ops.len() as i32);
        for op in &page.ops {
            match op {
                #[cfg(feature = "opentype")]
                PageOp::Native(run) => {
                    let font = &run.font;
                    // Only LuaTeX rounds native run origins to the document precision.
                    out.data
                        .push(if font.uses_lua_metrics() { b'G' } else { b'g' });
                    let key = Arc::as_ptr(font) as usize;
                    let digest = self
                        .native_faces
                        .entry(key)
                        .or_insert_with(|| md5(font.face().data()));
                    out.plain(digest);
                    let opts = font.options();
                    out.numbers([
                        run.h,
                        run.v,
                        font.size(),
                        font.face().index() as i32,
                        opts.extend,
                        opts.slant,
                        font.embolden(),
                        i32::from(run.actual_text),
                    ]);
                    out.plain(opts.color.as_ref().map_or(&[], |c| c.as_slice()));
                    out.plain(font.mapped_text(&run.word.text).as_bytes());
                    out.number(run.word.glyphs.len() as i32);
                    for g in run.word.glyphs.iter() {
                        out.numbers([i32::from(g.id), g.x, g.y, g.cluster as i32]);
                    }
                }
                PageOp::Chars {
                    font,
                    v,
                    start,
                    end,
                } => {
                    out.data.push(b'c');
                    self.font(out, *font);
                    out.numbers([*v, (end - start) as i32]);
                    for char in &page.chars[*start as usize..*end as usize] {
                        out.data.push(char.code);
                        out.number(char.h);
                    }
                }
                PageOp::Rule {
                    h,
                    v,
                    width,
                    height,
                    origin: _,
                } => {
                    out.data.push(b'r');
                    out.numbers([*h, *v, *width, *height]);
                }
                PageOp::Literal { mode, h, v, data } => {
                    out.data.extend_from_slice(&[b'l', *mode as u8]);
                    out.numbers([*h, *v]);
                    out.plain(data);
                }
                PageOp::Save { h, v } => {
                    out.data.push(b's');
                    out.numbers([*h, *v]);
                }
                PageOp::Restore { h, v } => {
                    out.data.push(b't');
                    out.numbers([*h, *v]);
                }
                PageOp::SetMatrix { h, v, data } => {
                    out.data.push(b'm');
                    out.numbers([*h, *v]);
                    out.plain(data);
                }
                PageOp::Object {
                    object,
                    h,
                    v,
                    width,
                    height,
                    origin: _,
                } => {
                    out.data.push(b'o');
                    out.numbers([*h, *v, *width, *height]);
                    out.object(*object);
                }
            }
        }
        out.number(page.annotations.len() as i32);
        for annotation in &page.annotations {
            let rect = annotation.rect;
            out.numbers([rect.left, rect.top, rect.right, rect.bottom]);
            match &annotation.spec {
                Spec::Annotation { data, .. } => {
                    out.data.push(b'a');
                    out.code(data);
                }
                Spec::Link { attr, action, .. } => {
                    out.data.push(b'l');
                    out.optional_code(attr.as_deref());
                    self.action(out, action, index);
                }
                _ => {}
            }
        }
        // Pages without articles keep their previous identity.
        if !page.beads.is_empty() {
            out.number(-(page.beads.len() as i32));
            for bead in &page.beads {
                out.plain(format!("{:?}", bead.id).as_bytes());
                out.optional_code(bead.attr.as_deref());
                let rect = bead.rect;
                out.numbers([rect.left, rect.top, rect.right, rect.bottom]);
            }
        }
        out.number(page.dests.len() as i32);
        for dest in &page.dests {
            if let DestKind::Object(object) = dest.kind {
                out.plain(format!("{:?}", dest.id).as_bytes());
                out.object(object);
                continue;
            }
            out.plain(format!("{:?} {:?} {:?}", dest.id, dest.kind, dest.rect).as_bytes());
        }
        out.number(page.objects.len() as i32);
        for &object in &page.objects {
            out.object(object);
        }
        if let Some(image) = page.group {
            out.object(image);
        }
        out.optional_code(page.attr.as_deref());
        out.optional_code(page.resources.as_deref());
        // The mark before each one tells which it is.
        for (mark, more) in [(b'f', &page.more_fonts), (b'x', &page.more_objects)] {
            if let Some(more) = more {
                out.data.push(mark);
                out.code(more);
            }
        }
    }

    fn font(&self, out: &mut Description, font: i32) {
        let state = self.document.state;
        if let Some(engine) = self.document.fonts.get(font as usize) {
            out.plain(engine.tfm.as_bytes());
            out.numbers([engine.size, engine.expand, engine.shift]);
        }
        out.optional_code(state.font_attrs.get(&font).map(|attr| &**attr));
        out.data
            .push(u8::from(state.no_unicode_fonts.contains(&font)));
    }

    fn action(&self, out: &mut Description, action: &Action, index: Option<usize>) {
        match action {
            Action::User(data) => out.code(data),
            Action::Goto {
                file: None,
                target: Target::Dest(id),
                ..
            } => {
                // Within the page the destination itself is in the description.
                out.plain(
                    match self.dests.get(id) {
                        Some((page, _)) if Some(*page) == index => format!("here {id:?}"),
                        place => format!("{place:?}"),
                    }
                    .as_bytes(),
                );
            }
            Action::Goto { target, .. } if matches!(target, Target::Page(page, _) if Some(*page as usize) == index.map(|i| i + 1)) =>
            {
                out.plain(b"this page");
            }
            other => out.plain(format!("{other:?}").as_bytes()),
        }
    }

    fn object(&mut self, out: &mut Description, number: i32) {
        match self.document.state.object(number) {
            Some(Object::Raw(raw)) => {
                out.data.push(b'R');
                out.optional_code(raw.stream.as_deref());
                match raw.stream {
                    Some(_) => out.plain(&raw.data),
                    None => out.code(&raw.data),
                }
            }
            Some(Object::Form(form)) => {
                out.data.push(b'F');
                out.numbers([form.width, form.height, form.depth]);
                out.optional_code(form.attr.as_deref());
                out.optional_code(form.resources.as_deref());
                if form.placed_by_origin {
                    out.numbers([form.origin.0, form.origin.1]);
                }
                if let Some(contents) = form.contents.clone() {
                    self.page(out, &contents, None);
                }
            }
            Some(Object::Image(image)) => {
                out.data.push(b'I');
                out.numbers([image.width, image.height, image.depth, image.info.page]);
                out.plain(format!("{:?}", image.info.bbox).as_bytes());
                out.optional_code(image.attr.as_deref());
                if let Some(space) = image.color_space {
                    out.object(space);
                }
                if let Some((device, file)) = image.gamma {
                    out.numbers([device, file]);
                }
                let data: &Arc<[u8]> = &image.info.data;
                let digest = self
                    .images
                    .entry(data.as_ptr() as usize)
                    .or_insert_with(|| md5(data));
                out.data.extend_from_slice(digest);
            }
            Some(Object::Page(page)) => {
                out.data.push(b'P');
                out.number(*page);
            }
            Some(Object::Font(font)) => {
                out.data.push(b'T');
                let font = *font;
                self.font(out, font);
            }
            Some(Object::Outline(_) | Object::Reserved | Object::Part(_)) | None => {
                out.data.push(b'N');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::output::OutputParams;
    use crate::pdf::page::{DestKind, LiteralMode, PageRect, PlacedAnnotation, PlacedDest};
    use crate::pdfstate::{PdfState, RawObject};

    /// One page with a resource, after `skipped` unrelated objects and `before` pages.
    fn state(skipped: usize, before: usize, resource: &str, target: &str) -> PdfState {
        let mut state = PdfState::default();
        for _ in 0..skipped {
            state.new_object(Object::Reserved);
        }
        let inner = state.new_object(Object::Raw(Arc::new(RawObject {
            stream: None,
            data: resource.as_bytes().into(),
            file: None,
        })));
        let link = state.new_object(Object::Reserved);
        let spec = Spec::Link {
            object: link,
            attr: None,
            action: Arc::new(Action::Goto {
                file: None,
                target: Target::Dest(DestId::Name(target.as_bytes().into())),
                new_window: None,
            }),
        };
        for _ in 0..before {
            state.pages.push(Arc::default());
        }
        let mut page = Page {
            resources: Some(format!("/ExtGState << /A {inner} 0 R >>").as_bytes().into()),
            ..Page::default()
        };
        page.push_char(0, b'a', 3, 4, skipped as u32);
        page.ops.push(PageOp::Literal {
            mode: LiteralMode::Page,
            h: 0,
            v: 0,
            data: Arc::from(*b"/A gs"),
        });
        page.annotations.push(PlacedAnnotation {
            object: link,
            rect: PageRect::default(),
            spec,
        });
        page.dests.push(PlacedDest {
            id: DestId::Name(Arc::from(*b"here")),
            kind: DestKind::Fit,
            rect: PageRect::default(),
        });
        state.pages.push(Arc::new(page));
        state
    }

    fn digest(state: &PdfState) -> String {
        let document = Document {
            state,
            fonts: &[],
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
        PageDigests::new(&document).digest(state.pages.len() - 1)
    }

    #[test]
    fn digests_depend_on_contents_and_not_on_numbers() {
        let first = digest(&state(0, 0, "<< /CA 0.5 >>", "here"));
        assert_eq!(digest(&state(9, 4, "<< /CA 0.5 >>", "here")), first);
        assert_ne!(digest(&state(0, 0, "<< /CA 0.6 >>", "here")), first);
        assert_ne!(digest(&state(0, 0, "<< /CA 0.5 >>", "gone")), first);
    }
}
