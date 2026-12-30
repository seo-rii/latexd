//! Native glyph runs in a page, a form or a stand-alone preview.
//! The font objects are reserved on first use and subset after the last page.
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Arc;

use super::{Content, PdfWriter, bp, number};
use crate::pdf::native::NativeFontUse;
use crate::pdf::page::PlacedWord;
use crate::state::NativeFont;

#[derive(Default)]
pub(super) struct Fonts {
    entries: Vec<Entry>,
    error: Option<String>,
}

struct Entry {
    font: Arc<NativeFont>,
    object: usize,
    usage: NativeFontUse,
}

impl Fonts {
    pub(super) fn draw(
        &mut self,
        run: &PlacedWord,
        content: &mut Content,
        writer: &mut PdfWriter,
        used: &mut BTreeSet<usize>,
    ) {
        if self.error.is_some() || run.word.glyphs.is_empty() {
            return;
        }
        let font = &run.font;
        let options = font.options();
        if options.vertical {
            self.error = Some("Vertical native fonts require XDV output".into());
            return;
        }
        let index = match self.entries.iter().position(|e| Arc::ptr_eq(&e.font, font)) {
            Some(index) => index,
            None => {
                let usage = match NativeFontUse::new(font.clone()) {
                    Ok(usage) => usage,
                    Err(message) => {
                        self.error = Some(message);
                        return;
                    }
                };
                self.entries.push(Entry {
                    font: font.clone(),
                    object: writer.reserve(),
                    usage,
                });
                self.entries.len() - 1
            }
        };
        used.insert(index);
        let entry = &mut self.entries[index];
        content.end_text();
        content.out.push_str("q\n");
        if let Some([r, g, b, alpha]) = options.color {
            let [r, g, b] = [r, g, b].map(channel);
            let _ = writeln!(content.out, "{r} {g} {b} rg {r} {g} {b} RG");
            if alpha < 255 {
                let _ = writeln!(content.out, "/NA{index} gs");
            }
        }
        let word = &run.word;
        let ends = run.cluster_ends();
        // Preserve logical order for RTL runs and repeated clusters. A single
        // CID cannot describe the source text of a ligature in all contexts.
        let actual = !word.text.is_empty()
            && (run.actual_text
                || ends.len() != word.text.chars().count()
                || word.glyphs.iter().any(|g| g.id == 0)
                || word.glyphs.windows(2).any(|g| g[0].cluster >= g[1].cluster));
        if actual {
            content.out.push_str("/Span << /ActualText <FEFF");
            for u in font.mapped_text(&word.text).encode_utf16() {
                let _ = write!(content.out, "{u:04X}");
            }
            content.out.push_str("> >> BDC\n");
        }
        let size = number(bp(font.size()), 5);
        let _ = writeln!(content.out, "BT /N{index} {size} Tf");
        if font.embolden() != 0 {
            let _ = writeln!(
                content.out,
                "2 Tr {} w",
                number(bp(font.embolden()).abs(), 5)
            );
        }
        let extend = number(f64::from(options.extend) / 65536.0, 6);
        let slant = number(f64::from(options.slant) / 65536.0, 6);
        // LuaTeX prints the start of a text run at \pdfvariable decimaldigits
        // precision. Move its glyphs together so rounding the origin does not
        // change the advances or the placement of marks within the run.
        let (dx, dy) = if font.uses_lua_metrics() {
            let first = &word.glyphs[0];
            let (x, y) = content.point(run.h.wrapping_add(first.x), run.v.wrapping_add(first.y));
            (content.rounded(x) - x, content.rounded(y) - y)
        } else {
            (0.0, 0.0)
        };
        let mut previous = None;
        for glyph in word.glyphs.iter() {
            let at = glyph.cluster as usize;
            let text = if previous == Some(at) {
                ""
            } else {
                ends.get(&at)
                    .and_then(|&end| word.text.get(at..end))
                    .unwrap_or("")
            };
            previous = Some(at);
            let cid = if word.text.is_empty() {
                entry.usage.encode_explicit(glyph.id)
            } else {
                entry.usage.encode(glyph.id, &font.mapped_text(text))
            };
            let (x, y) = content.point(run.h.wrapping_add(glyph.x), run.v.wrapping_add(glyph.y));
            let _ = writeln!(
                content.out,
                "{extend} 0 {slant} 1 {} {} Tm <{cid:04X}> Tj",
                number(x + dx, 5),
                number(y + dy, 5)
            );
        }
        content.out.push_str("ET\n");
        if actual {
            content.out.push_str("EMC\n");
        }
        content.out.push_str("Q\n");
    }

    pub(super) fn resources(&self, out: &mut String, used: &BTreeSet<usize>) {
        for &i in used {
            let _ = write!(out, " /N{i} {} 0 R", self.entries[i].object);
        }
    }

    pub(super) fn transparency(&self, out: &mut String, used: &BTreeSet<usize>) {
        let mut open = false;
        for &i in used {
            if let Some([_, _, _, alpha]) = self.entries[i].font.options().color
                && alpha < 255
            {
                if !open {
                    out.push_str("/ExtGState <<");
                    open = true;
                }
                let a = channel(alpha);
                let _ = write!(out, " /NA{i} << /ca {a} /CA {a} >>");
            }
        }
        if open {
            out.push_str(" >>\n");
        }
    }

    pub(super) fn finish(&mut self, writer: &mut PdfWriter) -> Result<(), String> {
        if let Some(message) = self.error.take() {
            return Err(message);
        }
        for entry in &self.entries {
            entry.usage.write(writer, entry.object)?;
        }
        Ok(())
    }
}

fn channel(value: u8) -> String {
    number(f64::from(value) / 255.0, 5)
}
