//! Annotations, links, destinations, outlines and article threads.

use std::sync::Arc;

use super::transform::Placement;
use super::value::{Dict, Reader, Value, escaped};
use super::{Outcome, SpecialResult};
use crate::pdf::output::{bp, sp};
use crate::pdf::page::{
    Bytes, DestId, DestKind, Page, PageOp, PageRect, PlacedAnnotation, PlacedDest,
};
use crate::pdf::writer::number;
use crate::pdfstate::{Action, Object, Outline, RawObject, Spec, Target};
use crate::state::{Engine, Scaled};

/// An open `pdf:bann`. Its rectangles surround the characters and pictures that come
/// before `pdf:eann`, one rectangle for each box on the level of the start.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenArea {
    /// The object number does not count.
    spec: Spec,
    /// The object of the first rectangle if it has a name.
    object: Option<i32>,
    level: i32,
    /// `pdf:nolink` ends the collection of material until `pdf:link`.
    paused: bool,
    /// False between the boxes on the level of the start.
    inside: bool,
    /// Contents of the page before this place are included already or do not count.
    seen: Mark,
    area: Option<PageRect>,
}

/// The number of operations and characters on a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Mark {
    ops: usize,
    chars: usize,
}

impl Mark {
    fn end_of(page: &Page) -> Self {
        Self {
            ops: page.ops.len(),
            chars: page.chars.len(),
        }
    }
}

impl OpenArea {
    pub(super) fn start_page(&mut self) {
        self.inside = false;
        self.seen = Mark::default();
    }
}

fn union(a: Option<PageRect>, b: PageRect) -> PageRect {
    a.map_or(b, |a| PageRect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    })
}

/// The bytes of a name in the form of [`DestId::Name`].
fn dest_name(name: &[u8]) -> DestId {
    let text = escaped(name);
    // This would look like a hexadecimal string.
    if text.starts_with(b"<") && text.ends_with(b">") {
        return DestId::Name([&b"("[..], &text, b")"].concat().into());
    }
    DestId::Name(text.into())
}

/// The action of a link or an outline entry, taken out of its dictionary.
fn take_action(dict: &mut Dict) -> Action {
    let target = match dict.get("A") {
        Some(Value::Dict(action)) => {
            let goto = action.get("S").is_some_and(|kind| kind.is_name("GoTo"));
            let mut keys = action.0.iter().map(|(key, _)| &**key);
            let plain = keys.all(|key| matches!(key, b"S" | b"D" | b"Type"));
            action.get("D").filter(|_| goto && plain)
        }
        Some(_) => None,
        None => dict.get("Dest"),
    };
    if let Some(name) = target.and_then(Value::decoded) {
        dict.remove("A");
        dict.remove("Dest");
        return Action::Goto {
            file: None,
            target: Target::Dest(dest_name(&name)),
            new_window: None,
        };
    }
    Action::User(Bytes::default())
}

impl Placement {
    /// The area of a rule with this size and its reference point at `(h, v)`.
    pub fn area(&self, h: Scaled, v: Scaled) -> PageRect {
        let [llx, lly, urx, ury] = self.bbox.unwrap_or([
            0.0,
            -self.depth.unwrap_or(0.0),
            self.width.unwrap_or(0.0),
            self.height.unwrap_or(0.0),
        ]);
        PageRect {
            left: h.wrapping_add(sp(llx)),
            top: v.wrapping_sub(sp(ury)),
            right: h.wrapping_add(sp(urx)),
            bottom: v.wrapping_sub(sp(lly)),
        }
    }
}

impl Engine {
    // --- annotations -----------------------------------------------------------------

    fn annotation_spec(mut dict: Dict) -> Spec {
        dict.remove("Type");
        dict.remove("Rect");
        if !dict.get("Subtype").is_some_and(|kind| kind.is_name("Link")) {
            return Spec::Annotation {
                object: 0,
                data: dict.entries().into(),
            };
        }
        let (attr, action) = match take_action(&mut dict) {
            Action::User(_) => (None, Action::User(dict.entries().into())),
            action => {
                dict.remove("Subtype");
                (Some(dict.entries().into()), action)
            }
        };
        Spec::Link {
            object: 0,
            attr,
            action: Arc::new(action),
        }
    }

    fn place_annotation(&mut self, object: Option<i32>, rect: PageRect, spec: &Spec) {
        let number = object.unwrap_or_else(|| self.pdf.new_object(Object::Reserved));
        let mut spec = spec.clone();
        if let Spec::Annotation { object, .. } | Spec::Link { object, .. } = &mut spec {
            *object = number;
        }
        self.pdf.page.annotations.push(PlacedAnnotation {
            object: number,
            rect,
            spec,
        });
    }

    fn optional_name(&mut self, reader: &mut Reader) -> SpecialResult<Option<i32>> {
        match reader.object_name() {
            Some(name) => self.define_name(&name).map(Some),
            None => Ok(None),
        }
    }

    /// `pdf:ann @name width 1in height 10pt <<...>>`
    pub(super) fn annotation_special(&mut self, reader: &mut Reader) -> Outcome {
        let object = self.optional_name(reader)?;
        let placement = Placement::read(reader)?;
        let spec = Self::annotation_spec(self.read_dict(reader)?);
        let (h, v) = self.current_point();
        let rect = self.transformed(placement.area(h, v));
        self.place_annotation(object, rect, &spec);
        Ok(())
    }

    /// `pdf:bann @name <<...>>`
    pub(super) fn begin_link(&mut self, reader: &mut Reader) -> Outcome {
        if self.pdf.special.link.is_some() {
            return Err("another link is open".into());
        }
        let object = self.optional_name(reader)?;
        let dict = self.read_dict(reader)?;
        self.open_link(object, dict);
        Ok(())
    }

    pub(super) fn open_link(&mut self, object: Option<i32>, dict: Dict) {
        self.pdf.special.link = Some(Box::new(OpenArea {
            spec: Self::annotation_spec(dict),
            object,
            level: self.ship.cur_s,
            paused: false,
            inside: true,
            seen: Mark::end_of(&self.pdf.page),
            area: None,
        }));
    }

    pub(super) fn end_link_area(&mut self) -> Outcome {
        self.collect_link_area();
        self.flush_link_area();
        let link = self.pdf.special.link.take();
        link.map(|_| ()).ok_or_else(|| "no link is open".into())
    }

    /// `pdf:nolink` and `pdf:link`
    pub(super) fn pause_link(&mut self, paused: bool) {
        self.collect_link_area();
        if let Some(link) = &mut self.pdf.special.link {
            link.paused = paused;
        }
    }

    /// Called at the start of each box while a link is open.
    pub(crate) fn link_enters_box(&mut self) {
        let level = self.ship.cur_s;
        let seen = Mark::end_of(&self.pdf.page);
        if let Some(link) = &mut self.pdf.special.link
            && link.level == level
        {
            link.inside = true;
            link.seen = seen;
        }
    }

    /// Called at the end of each box while a link is open.
    pub(crate) fn link_leaves_box(&mut self) {
        let level = self.ship.cur_s;
        if let Some(link) = &self.pdf.special.link
            && link.level == level
        {
            self.collect_link_area();
            self.flush_link_area();
        }
    }

    /// Makes an annotation of the material so far.
    pub(super) fn flush_link_area(&mut self) {
        let margin = self.pdf.special.link_margin;
        let Some(link) = &mut self.pdf.special.link else {
            return;
        };
        link.inside = false;
        let Some(area) = link.area.take() else { return };
        let rect = PageRect {
            left: area.left.wrapping_sub(margin),
            top: area.top.wrapping_sub(margin),
            right: area.right.wrapping_add(margin),
            bottom: area.bottom.wrapping_add(margin),
        };
        let (object, spec) = (link.object.take(), link.spec.clone());
        self.place_annotation(object, rect, &spec);
    }

    /// What has come since the last call does not belong to the link.
    pub(super) fn skip_link_area(&mut self) {
        let seen = Mark::end_of(&self.pdf.page);
        if let Some(link) = &mut self.pdf.special.link {
            link.seen = seen;
        }
    }

    /// Adds what has come since the last call. The transformation must have been the
    /// same all the time.
    pub(super) fn collect_link_area(&mut self) {
        let page = &self.pdf.page;
        let end = Mark::end_of(page);
        let Some(link) = &self.pdf.special.link else {
            return;
        };
        let seen = link.seen;
        let mut area = None;
        if link.inside && !link.paused && seen != end {
            // New characters can belong to an old operation.
            let first = seen.ops.saturating_sub(1).min(page.ops.len());
            for (index, op) in page.ops.iter().enumerate().skip(first) {
                match op {
                    PageOp::Chars {
                        font,
                        v,
                        start,
                        end,
                    } => {
                        let start = (*start as usize).max(seen.chars);
                        for char in page.chars.get(start..*end as usize).unwrap_or_default() {
                            let info = self.char_info(*font, i32::from(char.code));
                            let size = info.b1();
                            let rect = PageRect {
                                left: char.h,
                                top: v.wrapping_sub(self.char_height(*font, size)),
                                right: char.h.wrapping_add(self.char_width(*font, info)),
                                bottom: v.wrapping_add(self.char_depth(*font, size)),
                            };
                            area = Some(union(area, rect));
                        }
                    }
                    PageOp::Object {
                        h,
                        v,
                        width,
                        height,
                        ..
                    } if index >= seen.ops => {
                        let rect = PageRect {
                            left: *h,
                            top: v.wrapping_sub(*height),
                            right: h.wrapping_add(*width),
                            bottom: *v,
                        };
                        area = Some(union(area, rect));
                    }
                    _ => {}
                }
            }
        }
        let area = area.map(|area| self.transformed(area));
        if let Some(link) = &mut self.pdf.special.link {
            link.seen = end;
            if let Some(area) = area {
                link.area = Some(union(link.area, area));
            }
        }
    }

    // --- destinations ------------------------------------------------------------------

    /// `pdf:dest (name) [@thispage /XYZ @xpos @ypos null]`
    pub(super) fn dest_special(&mut self, reader: &mut Reader) -> Outcome {
        let name = reader.value().and_then(|name| name.decoded());
        let name = name.ok_or("the name of the destination is not a string")?;
        let value = self.read_value(reader)?;
        self.add_destination(&name, value)
    }

    pub(super) fn add_destination(&mut self, name: &[u8], value: Value) -> Outcome {
        let array = match value {
            Value::Dict(mut dict) => dict.remove("D"),
            value => Some(value),
        };
        let Some(Value::Array(items)) = array else {
            return Err("the destination is not an array".into());
        };
        let id = dest_name(name);
        if !Arc::make_mut(&mut self.pdf.dests).insert(id.clone()) {
            return Err("this destination is already defined".into());
        }
        let (h, v) = self.current_point();
        let (kind, rect) = self.standard_view(&items).unwrap_or_else(|| {
            let array = RawObject {
                stream: None,
                data: Value::Array(items).bytes(),
                file: None,
            };
            let object = self.pdf.new_object(Object::Raw(Arc::new(array)));
            let place = PageRect {
                left: h,
                top: v,
                right: h,
                bottom: v,
            };
            (DestKind::Object(object), place)
        });
        self.pdf.page.dests.push(PlacedDest { id, kind, rect });
        Ok(())
    }

    /// The view if it is one that the page model knows, on this page.
    fn standard_view(&mut self, items: &[Value]) -> Option<(DestKind, PageRect)> {
        let this_page = self.pdf.page_object(self.ship.total_pages + 1);
        let [Value::Object(page), Value::Name(view), numbers @ ..] = items else {
            return None;
        };
        if *page != this_page {
            return None;
        }
        let height = self.page_size_in_specials().1;
        let x = |at: usize| Some(sp(numbers.get(at)?.number()?));
        let y = |at: usize| Some(height.wrapping_sub(x(at)?));
        let mut rect = PageRect::default();
        let kind = match &**view {
            b"XYZ" => {
                (rect.left, rect.top) = (x(0)?, y(1)?);
                let zoom = numbers.get(2).and_then(Value::number);
                let zoom = zoom.filter(|&zoom| zoom != 0.0);
                DestKind::Xyz {
                    zoom: zoom.map(|zoom| (zoom * 1000.0).round() as i32),
                }
            }
            b"Fit" => DestKind::Fit,
            b"FitB" => DestKind::FitB,
            b"FitH" | b"FitBH" => {
                rect.top = y(0)?;
                if &**view == b"FitH" {
                    DestKind::FitH
                } else {
                    DestKind::FitBh
                }
            }
            b"FitV" | b"FitBV" => {
                rect.left = x(0)?;
                if &**view == b"FitV" {
                    DestKind::FitV
                } else {
                    DestKind::FitBv
                }
            }
            b"FitR" => {
                rect = PageRect {
                    left: x(0)?,
                    bottom: y(1)?,
                    right: x(2)?,
                    top: y(3)?,
                };
                DestKind::FitR
            }
            _ => return None,
        };
        if kind != DestKind::FitR {
            (rect.right, rect.bottom) = (rect.left, rect.top);
        }
        Some((kind, rect))
    }

    // --- outlines ----------------------------------------------------------------------

    /// `pdf:out [-] 2 <<...>>`: `[]` is an open entry, `[-]` a closed one.
    pub(super) fn outline_special(&mut self, reader: &mut Reader) -> Outcome {
        let open = if reader.accept("[") {
            let closed = reader.accept("-");
            if !reader.accept("]") {
                return Err("only [] and [-] can stand before the level".into());
            }
            !closed
        } else {
            false
        };
        let level = reader.number().ok_or("the level is missing")? as i32;
        let mut dict = self.read_dict(reader)?;
        let action = take_action(&mut dict);
        let title = dict.remove("Title").unwrap_or_else(|| Value::string(b""));
        for key in ["Parent", "Prev", "Next", "First", "Last", "Count"] {
            dict.remove(key);
        }
        let outline = Outline {
            attr: Some(dict.entries().into()),
            action: Arc::new(action),
            count: if open { 1 } else { -1 },
            title: title.bytes(),
            level: Some(level),
        };
        let object = self.pdf.new_object(Object::Outline(Arc::new(outline)));
        self.pdf.outlines.push(object);
        Ok(())
    }

    // --- articles ----------------------------------------------------------------------

    /// `pdf:article @name <<...>>`
    pub(super) fn article_special(&mut self, reader: &mut Reader) -> Outcome {
        let name = reader.object_name().ok_or("the name is missing")?;
        let info = self.read_dict(reader)?;
        self.define_article(&name, info)?;
        Ok(())
    }

    fn define_article(&mut self, name: &[u8], info: Dict) -> SpecialResult<i32> {
        let object = self.define_name(name)?;
        let thread = Dict(vec![(b"I"[..].into(), Value::Dict(info))]);
        self.set_raw_dict(object, thread);
        Ok(object)
    }

    fn set_raw_dict(&mut self, object: i32, dict: Dict) {
        let raw = RawObject {
            stream: None,
            data: Value::Dict(dict).bytes(),
            file: None,
        };
        self.set_object(object, Object::Raw(Arc::new(raw)));
    }

    fn raw_dict(&self, object: i32) -> Option<Dict> {
        match self.pdf.object(object) {
            Some(Object::Raw(raw)) => Reader::new(&raw.data).dict(),
            _ => None,
        }
    }

    /// `pdf:bead @name width 5cm height 10cm <<...>>`: one more part of an article. The
    /// dictionary belongs to the article.
    pub(super) fn bead_special(&mut self, reader: &mut Reader) -> Outcome {
        let name = reader.object_name().ok_or("the name is missing")?;
        let placement = Placement::read(reader)?;
        let info = if reader.is_empty() {
            Dict::default()
        } else {
            self.read_dict(reader)?
        };
        let known = self.pdf.special.names.get(&name);
        let article = match known.filter(|named| named.defined) {
            Some(named) => named.object,
            None => self.define_article(&name, Dict::default())?,
        };
        let mut thread = self.raw_dict(article).ok_or("this is not an article")?;
        let Some(Value::Dict(old)) = thread.get("I") else {
            return Err("this is not an article".into());
        };
        let mut old = old.clone();
        old.merge(info, false);
        thread.set(b"I", Value::Dict(old));

        let (h, v) = self.current_point();
        let rect = self.transformed(placement.area(h, v));
        let height = self.page_size_in_specials().1;
        let corners = [
            rect.left,
            height.wrapping_sub(rect.bottom),
            rect.right,
            height.wrapping_sub(rect.top),
        ];
        let rect = corners
            .map(|value| Value::word(number(bp(value), 3)))
            .to_vec();
        let page = self.pdf.page_object(self.ship.total_pages + 1);
        let bead = self.pdf.new_object(Object::Reserved);
        let mut dict = Dict(vec![
            (b"Type"[..].into(), Value::name("Bead")),
            (b"T"[..].into(), Value::Object(article)),
            (b"P"[..].into(), Value::Object(page)),
            (b"R"[..].into(), Value::Array(rect)),
        ]);
        // The beads of an article form a ring.
        let first = match thread.get("F") {
            Some(&Value::Object(first)) => first,
            _ => {
                thread.set(b"F", Value::Object(bead));
                self.add_thread(article);
                bead
            }
        };
        let mut last = bead;
        if first != bead {
            let mut ring = self.raw_dict(first).unwrap_or_default();
            if let Some(&Value::Object(object)) = ring.get("V") {
                last = object;
            }
            ring.set(b"V", Value::Object(bead));
            self.set_raw_dict(first, ring);
            let mut ring = self.raw_dict(last).unwrap_or_default();
            ring.set(b"N", Value::Object(bead));
            self.set_raw_dict(last, ring);
        }
        dict.set(b"V", Value::Object(last));
        dict.set(b"N", Value::Object(first));
        self.set_raw_dict(bead, dict);
        self.set_raw_dict(article, thread);

        let attr = &mut self.pdf.special.page.attr;
        let mut beads = match attr.remove("B") {
            Some(Value::Array(beads)) => beads,
            _ => Vec::new(),
        };
        beads.push(Value::Object(bead));
        attr.set(b"B", Value::Array(beads));
        Ok(())
    }

    fn add_thread(&mut self, article: i32) {
        let mut catalog = Dict::from_entries(&self.pdf.catalog);
        let mut threads = match catalog.remove("Threads") {
            Some(Value::Array(threads)) => threads,
            _ => Vec::new(),
        };
        threads.push(Value::Object(article));
        catalog.set(b"Threads", Value::Array(threads));
        self.pdf.catalog = catalog.entries();
    }
}
