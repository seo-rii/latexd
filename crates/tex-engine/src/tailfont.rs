//! Fonts in the comparison of [`crate::tail`].
//!
//! With font expansion, a changed line may need an instance of a font that the earlier
//! run has made later or never. Then the fonts that follow have other numbers and other
//! places in the font memory. So [`FontPairs`] tells which font of one state is which
//! one of the other, and adds instances and local copies that only the new run has
//! made to the later states of the earlier run.

use std::sync::Arc;

use crate::constants::*;
use crate::fonts::FONT_MEM_SIZE;
use crate::micro::{horizontal_dimensions, per_mille};
use crate::paged::SharedWrites;
use crate::snapshot::Snapshot;
use crate::state::*;
use crate::strings::EMPTY_STRING;

/// No font has this number.
const UNKNOWN: i32 = -1;
/// An area that no file name has, since areas end with a slash.
const NO_AREA: i32 = b'?' as i32;

#[derive(Default)]
pub(crate) struct FontPairs {
    /// The number that each font of the new state has in the later states of the earlier
    /// run. Empty if all numbers are the same.
    numbers: Vec<i32>,
    added: Vec<AddedFont>,
    /// Font tables that were extended already, with the results.
    tables: Vec<(Arc<Vec<Font>>, Arc<Vec<Font>>)>,
    writes: SharedWrites<Word>,
}

/// A font that only the new run has made.
struct AddedFont {
    number: i32,
    origin: AddedOrigin,
    font: Font,
    /// The font data from `start` on.
    start: i32,
    data: Vec<Word>,
}

#[derive(Clone, Copy)]
enum AddedOrigin {
    Instance(i32),
    LocalCopy { text: i32, id: EqEntry },
}

impl AddedFont {
    fn end(&self) -> i32 {
        self.start + self.data.len() as i32
    }

    /// An extra \pdfcopyfont after all the other fonts. The caller checks that the
    /// other numbers agree. The ordinary state comparison still checks the meaning
    /// of the control sequence, its save stack, boxes, marks and PDF resources.
    fn local_copy(
        a: &Snapshot,
        b: &Snapshot,
        last: &Snapshot,
        same_string: &dyn Fn(i32, i32) -> bool,
    ) -> Option<Self> {
        let (x, y, end) = (&a.rest, &b.rest, &last.rest);
        let number = x.font_ptr;
        let copy = font(a, number)?;
        let range = data_range(copy);
        let text = a.hash.get(FONT_ID_BASE + number).text;
        let id = a.eqtb.get(FONT_ID_BASE + number);
        let plain_copy = FontMicro {
            is_copy: true,
            ..FontMicro::default()
        };
        if copy.micro.as_deref() != Some(&plain_copy)
            || i32::from(id.level) <= LEVEL_ONE
            || id.equiv != number
            || range != (y.fmem_ptr..x.fmem_ptr)
        {
            return None;
        }
        // No later allocation may occupy this slot. A format dump, the final
        // statistics and a Lua callback could observe the changed font count.
        if x.config.program != Program::PdfTex
            || !x.config.defer_pdf
            || end.format_ident != y.format_ident
            || end.font_ptr != y.font_ptr
            || end.fmem_ptr != y.fmem_ptr
            || last.eqtb.get(INT_BASE + TRACING_STATS_CODE).equiv > 0
        {
            return None;
        }
        // Keep only names already available at the same string numbers. A later
        // \font lookup must still find the original before it reaches the copy.
        let known = [copy.name, copy.area, text]
            .into_iter()
            .all(|s| s < y.str_ptr && same_string(s, s));
        let original = (NULL_FONT + 1..=y.font_ptr).any(|k| {
            font(b, k).is_some_and(|f| {
                (f.name, f.area, f.size, f.dsize) == (copy.name, copy.area, copy.size, copy.dsize)
            })
        });
        (known && original).then(|| Self {
            number,
            origin: AddedOrigin::LocalCopy { text, id },
            font: Font {
                glue: NULL,
                ..copy.clone()
            },
            start: range.start,
            data: range.map(|at| a.font_info.get(at)).collect(),
        })
    }
}

/// A number that no font has, because an instance was added after it.
fn unused_font() -> Font {
    Font {
        name: EMPTY_STRING,
        area: NO_AREA,
        size: -1,
        ..Font::default()
    }
}

fn is_unused(font: &Font) -> bool {
    font.size == -1 && font.area == NO_AREA
}

fn font(state: &Snapshot, number: i32) -> Option<&Font> {
    let engine = &*state.rest;
    let known = (NULL_FONT..=engine.font_ptr).contains(&number);
    let font = engine.fonts.get(number as usize).filter(|_| known)?;
    (!is_unused(font)).then_some(font)
}

/// The base font and the ratio of an instance that the engine has calculated.
fn instance(state: &Snapshot, number: i32) -> Option<(i32, i32)> {
    let micro = font(state, number)?.micro.as_ref()?;
    let base = font(state, micro.base_font)?.micro.as_ref()?;
    let own = micro.expand_ratio != 0 && base.auto_expand;
    own.then_some((micro.base_font, micro.expand_ratio))
}

/// Where the data of a font is. Like in `duplicate_font`, a font without characters has
/// no character table.
fn data_range(font: &Font) -> std::ops::Range<i32> {
    let start = if font.bc > font.ec {
        font.width_base
    } else {
        font.char_base + font.bc
    };
    start..font.param_base + font.params + 1
}

/// The font after its data has moved, without what other parts of the state determine.
fn moved(font: &Font, shift: i32) -> Font {
    Font {
        // The glue is a copy of numbers in the data.
        glue: NULL,
        // Only a DVI file needs to know.
        used: false,
        name: 0,
        area: 0,
        micro: None,
        bchar_label: match font.bchar_label {
            NON_ADDRESS => NON_ADDRESS,
            label => label + shift,
        },
        char_base: font.char_base + shift,
        width_base: font.width_base + shift,
        height_base: font.height_base + shift,
        depth_base: font.depth_base + shift,
        italic_base: font.italic_base + shift,
        lig_kern_base: font.lig_kern_base + shift,
        kern_base: font.kern_base + shift,
        exten_base: font.exten_base + shift,
        param_base: font.param_base + shift,
        ..font.clone()
    }
}

/// Compares the metrics of two fonts. The data below `common` is known to be the same.
fn same_metrics(a: &Snapshot, x: &Font, b: &Snapshot, y: &Font, common: i32) -> bool {
    let shift = y.param_base - x.param_base;
    let mut data = data_range(x);
    moved(x, shift) == moved(y, 0)
        && (shift == 0 && data.end <= common
            || data.all(|at| a.font_info.get(at) == b.font_info.get(at + shift)))
}

/// True if the instance `k` is what the engine would make from the present metrics of
/// its base font.
fn is_fresh(state: &Snapshot, k: i32) -> bool {
    let Some((base, ratio)) = instance(state, k) else {
        return false;
    };
    let (Some(x), Some(y)) = (font(state, base), font(state, k)) else {
        return false;
    };
    let shift = y.param_base - x.param_base;
    let expected = Font {
        check: Word::ZERO,
        ..moved(x, shift)
    };
    let scaled: Vec<_> = horizontal_dimensions(x).into();
    let same_data = data_range(x).all(|at| {
        let word = state.font_info.get(at);
        let word = if scaled.iter().any(|range| range.contains(&at)) {
            Word::of_int(per_mille(word.int(), 1000 + ratio))
        } else {
            word
        };
        word == state.font_info.get(at + shift)
    });
    let is_copy = |font: &Font| font.micro.as_ref().is_some_and(|micro| micro.is_copy);
    let micro = FontMicro {
        expand_ratio: ratio,
        base_font: base,
        is_copy: is_copy(x),
        ..FontMicro::default()
    };
    expected == moved(y, 0) && same_data && y.micro.as_deref() == Some(&micro)
}

/// True if every font of `state` has the same number and place in `last`.
pub(crate) fn has_numbers_of(state: &Snapshot, last: &Snapshot) -> bool {
    let name = |state: &Snapshot, s: i32| -> Vec<u8> { state.string(s).collect() };
    (NULL_FONT..=state.rest.font_ptr).all(|f| match (font(state, f), font(last, f)) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(x), Some(y)) if x.param_base != y.param_base => false,
        (Some(x), Some(y)) => match (instance(state, f), instance(last, f)) {
            (None, None) => {
                x.size == y.size
                    && name(state, x.name) == name(last, y.name)
                    && name(state, x.area) == name(last, y.area)
            }
            (x, y) => x == y,
        },
    })
}

/// The codes and limits of a font without the numbers of other fonts.
fn codes(micro: &FontMicro) -> FontMicro {
    FontMicro {
        stretch_font: NULL_FONT,
        shrink_font: NULL_FONT,
        base_font: NULL_FONT,
        // The list helps to find an instance that would be made otherwise.
        instances: Vec::new(),
        ..micro.clone()
    }
}

impl FontPairs {
    /// Pairs the fonts of `a`, the new state, with those of `b`. The states of the
    /// earlier run after `b` are in `later`, and `last` is its end. A font must have
    /// the same number in all states of that run.
    pub fn new(
        a: &Snapshot,
        b: &Snapshot,
        later: &[Snapshot],
        last: &Snapshot,
        same_string: &dyn Fn(i32, i32) -> bool,
    ) -> Result<Self, &'static str> {
        let (x, y) = (&*a.rest, &*b.rest);
        let (top, other_top) = (x.font_ptr, y.font_ptr);
        let end = x.fmem_ptr.min(y.fmem_ptr);
        let common = a.font_info.first_difference(&b.font_info, end);
        if Arc::ptr_eq(&x.fonts, &y.fonts) && (top, x.fmem_ptr) == (other_top, y.fmem_ptr) {
            return match common == end {
                true => Ok(Self::default()),
                false => Err("font parameter"),
            };
        }

        let mut numbers = vec![UNKNOWN; top as usize + 1];
        numbers[0] = NULL_FONT;
        // The numbers of other fonts are higher than those of the fonts they are made of.
        let is_pair = |numbers: &[i32], i: i32, j: i32| {
            let (Some(p), Some(q)) = (font(a, i), font(b, j)) else {
                return false;
            };
            let origin = |font: &Font| {
                let micro = font.micro.as_ref();
                micro.map_or((NULL_FONT, 0, None, false), |micro| {
                    let kind = (micro.letter_space, micro.is_copy);
                    (micro.base_font, micro.expand_ratio, kind.0, kind.1)
                })
            };
            let ((base, ratio, space, copy), other) = (origin(p), origin(q));
            let base = numbers.get(base as usize).copied().unwrap_or(UNKNOWN);
            p.size == q.size
                && (base, ratio, space, copy) == other
                && (ratio != 0 || same_string(p.name, q.name) && same_string(p.area, q.area))
        };
        let mut waiting = Vec::new();
        let mut left: Vec<i32> = Vec::new();
        for f in NULL_FONT + 1..=top.max(other_top) {
            if is_pair(&numbers, f, f) {
                numbers[f as usize] = f;
                continue;
            }
            waiting.extend(font(a, f).map(|_| f));
            left.extend(font(b, f).map(|_| f));
        }
        let mut added = Vec::new();
        for i in waiting {
            if let Some(place) = left.iter().position(|&j| is_pair(&numbers, i, j)) {
                numbers[i as usize] = left.remove(place);
                continue;
            }
            let Some((base, ratio)) = instance(a, i) else {
                if i == top
                    && top == other_top + 1
                    && added.is_empty()
                    && left.is_empty()
                    && (NULL_FONT..=other_top).all(|k| numbers[k as usize] == k)
                    && let Some(copy) = AddedFont::local_copy(a, b, last, same_string)
                {
                    numbers[i as usize] = i;
                    added.push(copy);
                    continue;
                }
                return Err("font");
            };
            let base = numbers[base as usize];
            let font = Self::added(a, i, base, ratio, last, &added)?;
            numbers[i as usize] = font.number;
            added.push(font);
        }
        for j in left {
            // The new run will make it when it needs it.
            let same = instance(b, j).is_some_and(|(base, _)| {
                later.iter().chain([last]).all(|state| {
                    let (old, new) = (font(b, base), font(state, base));
                    old.zip(new).is_some_and(|(old, new)| {
                        let data = data_range(old);
                        moved(old, 0) == moved(new, 0)
                            && b.font_info.has_same_values(&state.font_info, data)
                    })
                })
            });
            if !same || !is_fresh(b, j) {
                return Err("instance of a font");
            }
        }

        let number = |f: i32| numbers.get(f as usize).copied().unwrap_or(UNKNOWN);
        for (i, &j) in (NULL_FONT..).zip(&numbers) {
            let (Some(p), Some(q)) = (font(a, i), font(b, j)) else {
                continue;
            };
            let same_micro = match (&p.micro, &q.micro) {
                (Some(p), Some(q)) => {
                    let others = |micro: &FontMicro| {
                        let FontMicro {
                            stretch_font,
                            shrink_font,
                            base_font,
                            ..
                        } = *micro;
                        [stretch_font, shrink_font, base_font]
                    };
                    others(p).map(number) == others(q)
                        && (Arc::ptr_eq(p, q) || codes(p) == codes(q))
                }
                (p, q) => p.is_none() && q.is_none(),
            };
            if !same_micro || !same_metrics(a, p, b, q, common) {
                return Err("font");
            }
            let (text, other) = (a.hash.get(FONT_ID_BASE + i), b.hash.get(FONT_ID_BASE + j));
            let (id, other_id) = (a.eqtb.get(FONT_ID_BASE + i), b.eqtb.get(FONT_ID_BASE + j));
            let same = same_string(text.text, other.text)
                && (id.kind, id.level) == (other_id.kind, other_id.level)
                && number(id.equiv) == other_id.equiv;
            if !same {
                return Err("name of a font");
            }
        }
        if number(top) != other_top {
            // Only the last font may get more parameters. Everything else is an error.
            let params = |state: &Snapshot| font(state, other_top).map(|font| font.params);
            let unused = params(b) == params(last) && y.errors.len() == last.rest.errors.len();
            if !unused {
                return Err("last font");
            }
        }
        let mut pairs = (NULL_FONT..).zip(&numbers);
        if pairs.all(|(i, &j)| i == j || font(a, i).is_none()) {
            numbers.clear();
        }
        Ok(Self {
            numbers,
            added,
            ..Self::default()
        })
    }

    /// Takes the instance `i` of the state `a` into the numbers of the earlier run.
    fn added(
        a: &Snapshot,
        i: i32,
        base: i32,
        ratio: i32,
        last: &Snapshot,
        others: &[AddedFont],
    ) -> Result<AddedFont, &'static str> {
        const FULL: &str = "too many fonts";
        let own = font(a, i).ok_or("font")?;
        let base_font = font(last, base).ok_or("font")?;
        let end = &*last.rest;
        let instances = base_font.micro.iter().flat_map(|micro| &micro.instances);
        let later = instances
            .copied()
            .find(|&k| instance(last, k) == Some((base, ratio)));
        let range = data_range(own);
        let (number, start) = match later.and_then(|k| Some((k, font(last, k)?))) {
            Some((k, known)) => {
                // The earlier run has made it later. It must not be another one.
                let codes = |font: &Font| font.micro.as_deref().map(codes);
                if !same_metrics(a, own, last, known, 0) || codes(own) != codes(known) {
                    return Err("instance of a font");
                }
                (k, data_range(known).start)
            }
            None => {
                let new = others.iter().filter(|font| font.number > end.font_ptr);
                let number = new.clone().map(|font| font.number).max();
                let start = new.map(AddedFont::end).max();
                (
                    number.unwrap_or(end.font_ptr) + 1,
                    start.unwrap_or(end.fmem_ptr),
                )
            }
        };
        let data: Vec<Word> = range.clone().map(|at| a.font_info.get(at)).collect();
        if number > FONT_MAX || start + data.len() as i32 > FONT_MEM_SIZE {
            return Err(FULL);
        }
        let micro = own.micro.as_deref().map(|micro| FontMicro {
            base_font: base,
            ..micro.clone()
        });
        let font = Font {
            name: EMPTY_STRING,
            area: NO_AREA,
            micro: micro.map(Arc::new),
            ..moved(own, start - range.start)
        };
        Ok(AddedFont {
            number,
            origin: AddedOrigin::Instance(base),
            font,
            start,
            data,
        })
    }

    /// The number of font `f` of the new state in the earlier run.
    pub fn number(&self, f: i32) -> i32 {
        if self.numbers.is_empty() {
            return f;
        }
        let number = self.numbers.get(f as usize);
        number.copied().unwrap_or(UNKNOWN)
    }

    /// True if this is the case for all fonts.
    pub fn are_the_same(&self) -> bool {
        self.numbers.is_empty()
    }

    /// Adds the fonts of the new run to a later state of the earlier run.
    pub fn add_to(&mut self, later: &mut Snapshot) {
        let missing: Vec<&AddedFont> = self
            .added
            .iter()
            .filter(|added| font(later, added.number).is_none())
            .collect();
        if missing.is_empty() {
            return;
        }
        for added in &missing {
            let to = FONT_ID_BASE + added.number;
            let (text, id) = match added.origin {
                AddedOrigin::Instance(base) => {
                    let from = FONT_ID_BASE + base;
                    (later.hash.get(from).text, later.eqtb.get(from))
                }
                AddedOrigin::LocalCopy { text, id } => (text, id),
            };
            let entry = HashEntry {
                text,
                ..later.hash.get(to)
            };
            later.hash.set(to, entry);
            later.eqtb.set(to, id);
            self.writes
                .write(&mut later.font_info, added.start, &added.data);
        }
        let engine = &mut *later.rest;
        let top = missing.iter().map(|added| added.number).max();
        let fonts = &engine.fonts;
        let known = self.tables.iter().find(|(old, _)| Arc::ptr_eq(old, fonts));
        let table = match known {
            Some((_, table)) => table.clone(),
            None => {
                let mut table = Vec::clone(fonts);
                table.truncate(engine.font_ptr as usize + 1);
                for added in &missing {
                    let number = added.number as usize;
                    if table.len() <= number {
                        table.resize(number + 1, unused_font());
                    }
                    table[number] = added.font.clone();
                    if let AddedOrigin::Instance(base) = added.origin
                        && let Some(micro) = &mut table[base as usize].micro
                    {
                        Arc::make_mut(micro).instances.push(added.number);
                    }
                }
                let table = Arc::new(table);
                self.tables.push((fonts.clone(), table.clone()));
                table
            }
        };
        engine.fonts = table;
        engine.font_ptr = engine.font_ptr.max(top.unwrap_or(NULL_FONT));
        let end = missing.iter().map(|added| added.end()).max();
        engine.fmem_ptr = engine.fmem_ptr.max(end.unwrap_or(0));
    }
}
