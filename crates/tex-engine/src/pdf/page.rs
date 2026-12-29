//! Typeset pages, independent of the output format.
//!
//! Positions are in scaled points from the top left corner of the page, with
//! `v` growing downwards.

use std::sync::Arc;

use crate::pdfstate::Spec;

/// Bytes that are copied to the output.
pub type Bytes = Arc<[u8]>;

/// How a literal sees the coordinate system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiteralMode {
    /// The current point becomes the origin.
    #[default]
    SetOrigin,
    /// The lower left corner of the page stays the origin.
    Page,
    /// Nothing changes, not even text mode.
    Direct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacedChar {
    pub code: u8,
    pub h: i32,
    /// See [`crate::origin`].
    pub origin: u32,
}

/// Native text remains self-contained across page snapshots. In particular,
/// a stand-alone page can subset the font without looking up a job-local number.
#[cfg(feature = "opentype")]
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedWord {
    pub h: i32,
    pub v: i32,
    pub font: Arc<crate::state::NativeFont>,
    pub word: Arc<crate::state::NativeWord>,
    pub actual_text: bool,
}

#[cfg(feature = "opentype")]
impl PlacedWord {
    /// Exclusive ends of logical clusters, even for runs in visual RTL order.
    pub fn cluster_ends(&self) -> std::collections::BTreeMap<usize, usize> {
        let mut starts = self
            .word
            .glyphs
            .iter()
            .map(|g| g.cluster as usize)
            .collect::<Vec<_>>();
        starts.sort_unstable();
        starts.dedup();
        starts.push(self.word.text.len());
        starts.windows(2).map(|pair| (pair[0], pair[1])).collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PageOp {
    #[cfg(feature = "opentype")]
    Native(PlacedWord),
    /// `chars[start..end]`, set in one font on one baseline.
    Chars {
        font: i32,
        v: i32,
        start: u32,
        end: u32,
    },
    /// `v` is the lower edge.
    Rule {
        h: i32,
        v: i32,
        width: i32,
        height: i32,
        origin: u32,
    },
    Literal {
        mode: LiteralMode,
        h: i32,
        v: i32,
        data: Bytes,
    },
    Save {
        h: i32,
        v: i32,
    },
    Restore {
        h: i32,
        v: i32,
    },
    /// The four numbers of `\pdfsetmatrix`.
    SetMatrix {
        h: i32,
        v: i32,
        data: Bytes,
    },
    /// A form or image object; `v` is the lower edge.
    Object {
        object: i32,
        h: i32,
        v: i32,
        width: i32,
        height: i32,
        origin: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PageRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// An annotation or one part of a link.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedAnnotation {
    /// 0 if the PDF file can choose it.
    pub object: i32,
    pub rect: PageRect,
    /// What the whatsit node said.
    pub spec: Spec,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DestId {
    Number(i32),
    Name(Bytes),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DestKind {
    Xyz {
        zoom: Option<i32>,
    },
    FitBh,
    FitBv,
    FitB,
    FitH,
    FitV,
    FitR,
    Fit,
    /// The array in the object with this number.
    Object(i32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedDest {
    pub id: DestId,
    pub kind: DestKind,
    pub rect: PageRect,
}

/// One rectangle in the reading order of an article.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedBead {
    pub id: DestId,
    pub attr: Option<Bytes>,
    pub rect: PageRect,
}

/// One page, or the contents of a form object.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Page {
    pub width: i32,
    pub height: i32,
    /// Non-unit pdfTeX magnification, in thousandths. Forms and pages whose
    /// contents are already transformed by the XDV driver leave this unset.
    pub mag: Option<i32>,
    /// `\count0` to `\count9` when the page was shipped.
    pub counts: [i32; 10],
    pub ops: Vec<PageOp>,
    pub chars: Vec<PlacedChar>,
    pub annotations: Vec<PlacedAnnotation>,
    pub beads: Vec<PlacedBead>,
    pub dests: Vec<PlacedDest>,
    /// Objects that `\pdfrefobj` asked for on this page.
    pub objects: Vec<i32>,
    /// The image that determines the transparency group of the page.
    pub group: Option<i32>,
    /// `\pdfpageattr` and `\pdfpageresources`.
    pub attr: Option<Bytes>,
    pub resources: Option<Bytes>,
    /// Entries of `/Font` and `/XObject` in the resources that `\special` adds to those
    /// of the contents.
    pub more_fonts: Option<Bytes>,
    pub more_objects: Option<Bytes>,
    /// The object of the resources if the document refers to it.
    pub resources_object: Option<i32>,
}

impl Page {
    /// Geometry outside the content stream is rounded in scaled points
    /// before conversion to PDF units. The result can exceed a TeX dimension.
    pub(crate) fn magnify(&self, value: i32) -> f64 {
        let value = f64::from(value);
        match self.mag {
            Some(mag) => (value * f64::from(mag) / 1000.0).round(),
            None => value,
        }
    }

    pub(crate) fn magnified_bp(&self, value: i32) -> f64 {
        self.magnify(value) / super::output::SP_PER_BP
    }

    /// Physical page size in PDF points, also used by the preview.
    pub fn size_bp(&self) -> [f64; 2] {
        [self.width, self.height].map(|value| self.magnified_bp(value))
    }

    /// Moves all contents.
    pub fn shift(&mut self, right: i32, down: i32) {
        for op in &mut self.ops {
            let (h, v) = match op {
                #[cfg(feature = "opentype")]
                PageOp::Native(run) => (Some(&mut run.h), &mut run.v),
                PageOp::Chars { v, .. } => (None, v),
                PageOp::Rule { h, v, .. }
                | PageOp::Literal { h, v, .. }
                | PageOp::Save { h, v }
                | PageOp::Restore { h, v }
                | PageOp::SetMatrix { h, v, .. }
                | PageOp::Object { h, v, .. } => (Some(h), v),
            };
            *v = v.wrapping_add(down);
            if let Some(h) = h {
                *h = h.wrapping_add(right);
            }
        }
        for char in &mut self.chars {
            char.h = char.h.wrapping_add(right);
        }
    }

    /// Adds a character and joins it with the previous ones if possible.
    pub fn push_char(&mut self, font: i32, code: u8, h: i32, v: i32, origin: u32) {
        let at = self.chars.len() as u32;
        self.chars.push(PlacedChar { code, h, origin });
        match self.ops.last_mut() {
            Some(PageOp::Chars {
                font: f,
                v: line,
                end,
                ..
            }) if *f == font && *line == v && *end == at => {
                *end = at + 1;
            }
            _ => self.ops.push(PageOp::Chars {
                font,
                v,
                start: at,
                end: at + 1,
            }),
        }
    }
}
