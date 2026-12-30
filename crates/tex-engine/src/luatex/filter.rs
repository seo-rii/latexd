//! Horizontal filters see a flat snapshot. Only its one-based ordinals can
//! come back from Lua. TeX owns the list and all references into it.
use super::{HPACK_FILTER, LATE_STREAM, PRE_LINEBREAK_FILTER};
use crate::constants::*;
use crate::extcodes::*;
use crate::state::*;
use std::fmt::{Arguments, Write};

// Reserve room for the group, pack arguments and closing syntax within the
// worker's 256 KiB input limit. Never pass a truncated list to a filter.
const MAX_BYTES: usize = 256 * 1024 - 80;
const MAX_NODES: usize = 4096;

#[derive(Clone, Copy)]
enum Target {
    ReadOnly,
    Kern(Ptr),
    Penalty(Ptr),
}

struct Snapshot {
    text: String,
    targets: Vec<Target>,
}

impl Snapshot {
    fn push(&mut self, target: Target, fields: Arguments<'_>) -> Option<()> {
        write!(self.text, "{{{fields}}},").ok()?;
        if self.text.len() > MAX_BYTES || self.targets.len() >= MAX_NODES {
            return None;
        }
        self.targets.push(target);
        Some(())
    }

    fn observe(&mut self, fields: Arguments<'_>) -> Option<()> {
        self.push(Target::ReadOnly, fields)
    }

    // Validate the complete reply before changing any part of the list.
    fn changes(&self, reply: &str) -> Option<Vec<(Target, i32)>> {
        let mut seen = vec![false; self.targets.len()];
        let mut changes = Vec::new();
        for item in reply.split(';') {
            let (index, value) = item.split_once(':')?;
            let i = index.parse::<usize>().ok()?.checked_sub(1)?;
            let target = *self.targets.get(i)?;
            let value = value.parse::<i32>().ok()?;
            let limit = match target {
                Target::ReadOnly => return None,
                Target::Kern(_) => MAX_DIMEN,
                Target::Penalty(_) => INFINITY,
            };
            if seen[i] || !(-limit..=limit).contains(&value) {
                return None;
            }
            seen[i] = true;
            changes.push((target, value));
        }
        Some(changes)
    }
}

#[cfg(feature = "opentype")]
fn glyph_codes(font: &NativeFont) -> Option<std::collections::BTreeMap<u16, char>> {
    let face = font.face();
    let parsed = ttf_parser::Face::parse(face.data(), face.index()).ok()?;
    let mut codes = std::collections::BTreeMap::new();
    for code in super::font::unicode_codes(&parsed).ok()? {
        let ch = char::from_u32(code as u32)?;
        if let Some(id) = parsed.glyph_index(ch) {
            codes.entry(id.0).or_insert(ch);
        }
    }
    for ch in font.private_codes() {
        codes.entry(font.glyph_of(ch)).or_insert(ch);
    }
    Some(codes)
}

impl Engine {
    /// Only explicit horizontal boxes have a packing specification. A
    /// paragraph has already acquired its final penalty and parfill glue.
    pub(crate) fn lua_list_filter(&mut self, head: Ptr, packing: Option<(i32, Scaled, i32)>) -> R {
        let (slot, group, size, mode) = match packing {
            Some((group, size, mode)) => {
                let name = if group == ADJUSTED_HBOX_GROUP {
                    "adjusted_hbox"
                } else {
                    "hbox"
                };
                (HPACK_FILTER, name, size, mode)
            }
            None => (PRE_LINEBREAK_FILTER, "", 0, ADDITIONAL),
        };
        if head == NULL || self.lua.callbacks & slot == 0 || self.config.program != Program::LuaTex
        {
            return Ok(());
        }
        let Some(mut snapshot) = self.lua_filter_snapshot(head, slot) else {
            self.print_err("Lua list filter input limit exceeded");
            self.help(&["The list was left unchanged. Use a smaller paragraph or box."]);
            return self.error();
        };
        let pack = if mode == EXACTLY {
            "exactly"
        } else {
            "additional"
        };
        write!(snapshot.text, "}},'{group}',{size},'{pack}','TLT')").unwrap();
        let mut reply = None;
        let text = std::mem::take(&mut snapshot.text);
        self.run_lua_call(text.into(), true, "callback", None, &mut reply)?;
        let Some(reply) = reply
            .and_then(super::CallbackValue::text)
            .filter(|s| !s.is_empty())
        else {
            return Ok(());
        };
        let Some(changes) = snapshot.changes(&reply) else {
            self.print_err("Invalid Lua list filter result");
            self.help(&["Only kern widths and penalty values can be changed."]);
            return self.error();
        };
        for (target, value) in changes {
            match target {
                Target::Kern(p) => self.set_width(p, value),
                Target::Penalty(p) => self.set_penalty(p, value),
                Target::ReadOnly => unreachable!(),
            }
        }
        Ok(())
    }

    fn lua_filter_snapshot(&self, mut p: Ptr, slot: u16) -> Option<Snapshot> {
        let mut list = Snapshot {
            text: format!("_list_filter({slot},{{"),
            targets: Vec::new(),
        };
        // TeX stores the paragraph context on the nest, not as a list node.
        if slot == PRE_LINEBREAK_FILTER {
            list.observe(format_args!("id=9"))?;
        }
        let mut font_spaces = None;
        // Most runs need no reverse lookup. Cache only for substituted
        // glyphs, and bound the number of cached entries per snapshot.
        #[cfg(feature = "opentype")]
        let mut substitutions = std::collections::BTreeMap::new();
        #[cfg(feature = "opentype")]
        let mut remaining_codes: usize = 262144;
        let mut remaining = MAX_NODES;
        while p != NULL {
            remaining = remaining.checked_sub(1)?;
            #[cfg(feature = "opentype")]
            if let Some(word) = self.native_word(p) {
                let font = self.fnt(word.font).native.as_ref()?;
                // Native words have already gone through the shaper. Report
                // protected glyphs, in visual order, so a second processor
                // does not reshape them. Keep the source scalar if it still
                // maps to the output, including aliases for the same glyph.
                let mut left = 0;
                for (i, glyph) in word.glyphs.iter().enumerate() {
                    let source = word
                        .text
                        .get(glyph.cluster as usize..)
                        .and_then(|s| s.chars().next())
                        .unwrap_or_default();
                    let code = if glyph.id == 0 || font.glyph_of(source) == glyph.id {
                        source
                    } else {
                        use std::collections::btree_map::Entry;
                        let codes = match substitutions.entry(word.font) {
                            Entry::Occupied(e) => e.into_mut(),
                            Entry::Vacant(e) => {
                                let codes = glyph_codes(font)?;
                                remaining_codes = remaining_codes.checked_sub(codes.len())?;
                                e.insert(codes)
                            }
                        };
                        codes.get(&glyph.id).copied().unwrap_or(source)
                    } as i32;
                    let right = word.glyphs.get(i + 1).map_or(self.width(p), |g| g.x);
                    let metrics = font.lua_glyph_metrics(glyph.id);
                    list.observe(format_args!(
                        "id=29,subtype=256,char={code},font={},width={},height={},depth={}",
                        word.font,
                        right.wrapping_sub(left),
                        metrics.height,
                        metrics.depth
                    ))?;
                    left = right;
                }
                p = self.link(p);
                continue;
            }
            if self.is_char_node(p) || self.type_(p) == LIGATURE_NODE {
                let (q, subtype) = if self.is_char_node(p) {
                    (p, 0)
                } else {
                    (self.lig_char(p), 2)
                };
                let (font, code) = (self.font(q), self.character(q));
                let info = self.char_info(font, code);
                let hd = self.height_depth(info);
                list.observe(format_args!(
                    "id=29,subtype={subtype},char={code},font={font},width={},height={},depth={}",
                    self.char_width(font, info),
                    self.char_height(font, hd),
                    self.char_depth(font, hd)
                ))?;
                p = self.link(p);
                continue;
            }
            let kind = self.type_(p);
            let subtype = self.subtype(p);
            match kind {
                HLIST_NODE | VLIST_NODE => {
                    let subtype = if kind == VLIST_NODE {
                        0
                    } else if subtype == 3 {
                        3
                    } else {
                        2
                    };
                    list.observe(format_args!(
                        "id={kind},subtype={subtype},width={},height={},depth={},shift={}",
                        self.width(p),
                        self.height(p),
                        self.depth(p),
                        self.shift_amount(p)
                    ))?;
                }
                RULE_NODE => list.observe(format_args!(
                    "id=2,subtype=0,width={},height={},depth={}",
                    self.width(p),
                    self.height(p),
                    self.depth(p)
                ))?,
                KERN_NODE if self.is_margin_kern(p) => list.observe(format_args!(
                    "id=28,subtype={},width={}",
                    i32::from(self.is_right_margin_kern(p)),
                    self.width(p)
                ))?,
                KERN_NODE => list.push(
                    Target::Kern(p),
                    format_args!("id=13,subtype={subtype},kern={}", self.width(p)),
                )?,
                PENALTY_NODE => {
                    let subtype = if slot == PRE_LINEBREAK_FILTER && p == self.cur_list.tail {
                        2
                    } else {
                        0
                    };
                    list.push(
                        Target::Penalty(p),
                        format_args!("id=14,subtype={subtype},penalty={}", self.penalty(p)),
                    )?;
                }
                GLUE_NODE => {
                    let q = self.glue_ptr(p);
                    // An ordinary interword space shares a font's glue spec.
                    let subtype = if subtype == NORMAL
                        && font_spaces
                            .get_or_insert_with(|| {
                                self.fonts
                                    .iter()
                                    .map(|f| f.glue)
                                    .collect::<std::collections::BTreeSet<_>>()
                            })
                            .contains(&q)
                    {
                        SPACE_SKIP_CODE + 1
                    } else if (THIN_MU_SKIP_CODE + 1..=THICK_MU_SKIP_CODE + 1).contains(&subtype) {
                        subtype + 1
                    } else {
                        subtype
                    };
                    // LuaTeX reserves order 1 for fi, before fil.
                    let order = |o: i32| if o == NORMAL { 0 } else { o + 1 };
                    list.observe(format_args!(
                        "id=12,subtype={subtype},width={},stretch={},shrink={},stretch_order={},shrink_order={}",
                        self.width(q), self.stretch(q), self.shrink(q),
                        order(self.stretch_order(q)), order(self.shrink_order(q))
                    ))?;
                }
                MATH_NODE => list.observe(format_args!(
                    "id=11,subtype={subtype},surround={}",
                    self.width(p)
                ))?,
                WHATSIT_NODE => {
                    let subtype = match subtype {
                        WRITE_NODE if self.write_stream(p) == LATE_STREAM => 8,
                        OPEN_NODE | WRITE_NODE | CLOSE_NODE | SPECIAL_NODE => subtype,
                        PDF_SAVE_POS_NODE => 7,
                        PDF_LITERAL_NODE => 16,
                        PDF_REFOBJ_NODE => 18,
                        PDF_ANNOT_NODE => 19,
                        PDF_START_LINK_NODE => 20,
                        PDF_END_LINK_NODE => 21,
                        PDF_DEST_NODE => 22,
                        PDF_THREAD_NODE => 24,
                        PDF_START_THREAD_NODE => 25,
                        PDF_END_THREAD_NODE => 26,
                        PDF_COLORSTACK_NODE => 29,
                        PDF_SETMATRIX_NODE => 30,
                        PDF_SAVE_NODE => 31,
                        PDF_RESTORE_NODE => 32,
                        _ => -1,
                    };
                    list.observe(format_args!("id=8,subtype={subtype}"))?;
                }
                INS_NODE | MARK_NODE | ADJUST_NODE | DISC_NODE => {
                    list.observe(format_args!("id={kind},subtype=0"))?;
                }
                UNSET_NODE => list.observe(format_args!("id=15,subtype=0"))?,
                _ => return None,
            }
            p = self.link(p);
        }
        Some(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_checked_against_the_original_kinds_and_bounds() {
        let list = Snapshot {
            text: String::new(),
            targets: vec![Target::ReadOnly, Target::Kern(41), Target::Penalty(38)],
        };
        assert!(matches!(
            list.changes("3:2147483647;2:-1073741823").as_deref(),
            Some([
                (Target::Penalty(38), INFINITY),
                (Target::Kern(41), -1073741823)
            ])
        ));
        for reply in [
            "2:1;1:3",
            "2:1;2:2",
            "0:1",
            "4:1",
            "41:1",
            "2:1073741824",
            "3:-2147483648",
            "2:1;3:x",
            "2:1;",
            "3:1:10",
        ] {
            assert!(list.changes(reply).is_none(), "accepted {reply}");
        }
    }
}
