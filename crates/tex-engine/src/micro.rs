//! The microtypography of pdfTeX, the part about fonts: the codes of single
//! characters (`\lpcode` and its relatives), letterspaced and copied fonts, and
//! the expanded instances of a font.
//!
//! The codes of a font are in [`FontMicro`]. A table of codes is empty until one
//! of its codes is set, since most fonts never need one. An expanded instance is
//! a font of its own, with scaled metrics; it knows its base font and uses the
//! codes of that font.

use std::sync::Arc;

use crate::constants::*;
use crate::extcodes::*;
use crate::fonts::FONT_MEM_SIZE;
use crate::state::*;

/// Largest value of `\lpcode` and most of its relatives, in thousandths of an em.
const MAX_CODE: i32 = 1000;
/// Limits for the arguments of `\pdffontexpand`, in thousandths.
const MAX_EXPANSION: i32 = 500;
const MAX_EXPANSION_STEP: i32 = 100;

/// `x` times `n` thousandths, rounded to the nearest value; halves are rounded away
/// from zero. If `n` is negative, the product is truncated, as in pdfTeX.
pub(crate) fn per_mille(x: Scaled, n: i32) -> Scaled {
    let exact = i64::from(x).abs() * i64::from(n);
    let magnitude = exact / 1000 + i64::from(exact % 1000 >= 500);
    let product = if x < 0 { -magnitude } else { magnitude };
    product.clamp(-i64::from(MAX_DIMEN), i64::from(MAX_DIMEN)) as Scaled
}

/// Where the widths, italic corrections and kerns of a font are.
pub(crate) fn horizontal_dimensions(font: &Font) -> [std::ops::Range<i32>; 3] {
    [
        font.width_base..font.height_base,
        font.italic_base..font.lig_kern_base,
        font.kern_base + KERN_BASE_OFFSET..font.exten_base,
    ]
}

impl FontMicro {
    /// The codes that belong to one of the primitives `\lpcode` ... `\knaccode`.
    fn codes(&self, table: i32) -> &Vec<i32> {
        match table {
            LP_CODE_BASE => &self.lp_code,
            RP_CODE_BASE => &self.rp_code,
            EF_CODE_BASE => &self.ef_code,
            KN_BS_CODE_BASE => &self.kn_bs_code,
            ST_BS_CODE_BASE => &self.st_bs_code,
            SH_BS_CODE_BASE => &self.sh_bs_code,
            KN_BC_CODE_BASE => &self.kn_bc_code,
            _ => &self.kn_ac_code,
        }
    }

    fn codes_mut(&mut self, table: i32) -> &mut Vec<i32> {
        match table {
            LP_CODE_BASE => &mut self.lp_code,
            RP_CODE_BASE => &mut self.rp_code,
            EF_CODE_BASE => &mut self.ef_code,
            KN_BS_CODE_BASE => &mut self.kn_bs_code,
            ST_BS_CODE_BASE => &mut self.st_bs_code,
            SH_BS_CODE_BASE => &mut self.sh_bs_code,
            KN_BC_CODE_BASE => &mut self.kn_bc_code,
            _ => &mut self.kn_ac_code,
        }
    }
}

/// The value of a code that was never set.
fn default_code(table: i32) -> i32 {
    if table == EF_CODE_BASE { 1000 } else { 0 }
}

impl Engine {
    fn micro_mut(&mut self, f: i32) -> &mut FontMicro {
        Arc::make_mut(self.fnt_mut(f).micro.get_or_insert_default())
    }

    /// The expansion of font `f` in thousandths; zero for all but instances.
    pub(crate) fn expand_ratio(&self, f: i32) -> i32 {
        let micro = self
            .fonts
            .get(f as usize)
            .and_then(|font| font.micro.as_ref());
        micro.map_or(0, |micro| micro.expand_ratio)
    }

    /// Whether `\pdffontexpand` allows other instances of font `f`.
    pub(crate) fn is_expandable(&self, f: i32) -> bool {
        matches!(&self.fnt(f).micro, Some(micro) if micro.step != 0)
    }

    /// Prints what the identifier of a font does not tell: the expansion, or with
    /// `\pdftracingfonts` the name and the size.
    pub(crate) fn print_font_details(&mut self, f: i32) {
        let ratio = self.expand_ratio(f);
        if self.pdf_tracing_fonts() > 0 {
            self.print_s(" (");
            self.slow_print(self.fnt(f).name);
            if self.fnt(f).size != self.fnt(f).dsize {
                self.print_char(i32::from(b'@'));
                self.print_scaled(self.fnt(f).size);
                self.print_s("pt");
            }
            self.print_char(i32::from(b')'));
        } else if ratio != 0 {
            self.print_s(if ratio > 0 { " (+" } else { " (" });
            self.print_int(ratio);
            self.print_char(i32::from(b')'));
        }
    }

    /// The value of `prev_depth` that suppresses the glue between two boxes (212).
    pub(crate) fn ignored_depth(&self) -> Scaled {
        if self.config.extended {
            self.pdf_ignored_dimen()
        } else {
            IGNORE_DEPTH
        }
    }

    // --- codes of characters ------------------------------------------------------

    /// The code of character `c` in the font `f`. An expanded instance uses the
    /// codes of its base font, even those that are set after its creation.
    pub(crate) fn font_code(&self, table: i32, f: i32, c: i32) -> i32 {
        let mut font = f;
        while let Some(micro) = &self.fnt(font).micro {
            if let Some(&code) = micro.codes(table).get(c as usize) {
                return code;
            }
            if micro.expand_ratio == 0 {
                break;
            }
            font = micro.base_font;
        }
        default_code(table)
    }

    /// A code of character `c` as a length: thousandths of the quad of the font.
    pub(crate) fn font_code_width(&self, table: i32, f: i32, c: i32) -> Scaled {
        match self.font_code(table, f, c) {
            0 => 0,
            code => per_mille(self.quad(f), code),
        }
    }

    /// `\tagcode`: what the metrics say about the character besides its size.
    fn tag_code(&self, f: i32, c: i32) -> i32 {
        let font = self.fnt(f);
        if c < font.bc || c > font.ec {
            return -1;
        }
        let i = self.char_info(f, c);
        match self.char_tag(i) {
            _ if !self.char_exists(i) => -1,
            EXT_TAG => 4,
            tag => tag,
        }
    }

    /// Assigns `\tagcode`: the bits of `-value` name the tags to remove (1 for
    /// ligatures and kerns, 2 for a larger character, 4 for an extensible one).
    /// The metrics are changed, so nothing brings a tag back.
    fn set_tag_code(&mut self, f: i32, c: i32, value: i32) {
        let tag = self.tag_code(f, c);
        let removed = value.saturating_neg().clamp(0, 7);
        if tag > 0 && tag & removed != 0 {
            let k = self.fnt(f).char_base + c;
            let i = self.font_info.get(k);
            let clean = Word::qqqq(i.b0(), i.b1(), i.b2() - self.char_tag(i), i.b3());
            self.font_info.set(k, clean);
        }
    }

    /// `\pdfnoligatures`: removes the ligatures and the kerns of a font.
    fn remove_ligatures(&mut self, f: i32) {
        for c in self.fnt(f).bc..=self.fnt(f).ec {
            self.set_tag_code(f, c, -LIG_TAG);
        }
    }

    /// The value of one of the integers of a font that pdfTeX adds (426). The
    /// font is known already, the character number follows.
    pub(crate) fn scan_font_code(&mut self, table: i32, f: i32) -> R<i32> {
        if table == NO_LIG_CODE {
            return Ok(0);
        }
        self.scan_char_num()?;
        let c = self.cur_val;
        Ok(if table == TAG_CODE {
            self.tag_code(f, c)
        } else {
            self.font_code(table, f, c)
        })
    }

    /// Assigns one of these integers (1253). All of them are global.
    pub(crate) fn assign_font_code(&mut self, table: i32, f: i32) -> R {
        if table == NO_LIG_CODE {
            self.remove_ligatures(f);
            return Ok(());
        }
        self.scan_char_num()?;
        let c = self.cur_val;
        self.scan_optional_equals()?;
        self.scan_int()?;
        let value = self.cur_val;
        if table == TAG_CODE {
            self.set_tag_code(f, c, value);
            return Ok(());
        }
        let least = if table == EF_CODE_BASE { 0 } else { -MAX_CODE };
        let codes = self.micro_mut(f).codes_mut(table);
        if codes.is_empty() {
            codes.resize(256, default_code(table));
        }
        codes[c as usize] = value.clamp(least, MAX_CODE);
        Ok(())
    }

    // --- fonts made from other fonts ----------------------------------------------

    /// The font that a `\pdfcopyfont` or `\letterspacefont` defines for the
    /// control sequence `u`. What follows the control sequence was not read yet.
    pub(crate) fn derived_font(&mut self, command: i32, u: i32) -> R<i32> {
        self.scan_optional_equals()?;
        self.scan_font_ident()?;
        let f = self.cur_val;
        if command == COPY_FONT_CODE {
            return self.copy_font(f);
        }
        self.scan_int()?;
        let amount = self.cur_val.clamp(-MAX_CODE, MAX_CODE);
        let k = self.letterspaced_font(u, f, amount)?;
        if self.scan_keyword("nolig")? {
            self.remove_ligatures(k);
        }
        Ok(k)
    }

    fn copy_font(&mut self, f: i32) -> R<i32> {
        if let Some(micro) = &self.fnt(f).micro {
            let reason = if micro.step != 0 {
                "cannot copy an expanded font"
            } else {
                "cannot copy a letterspaced font"
            };
            if micro.step != 0 || micro.letter_space.is_some() {
                return self.fatal_pdf_error("\\pdfcopyfont", reason);
            }
        }
        let k = self.duplicate_font(f)?;
        self.micro_mut(k).is_copy = true;
        Ok(k)
    }

    /// Loads font `f` once more and makes all its characters wider. The metrics
    /// come from the file, so changes of the font are not in the new one.
    fn letterspaced_font(&mut self, u: i32, f: i32, amount: i32) -> R<i32> {
        let (name, area, size) = (self.fnt(f).name, self.fnt(f).area, self.fnt(f).size);
        let k = self.read_font_info(u, name, area, size)?;
        if k == NULL_FONT {
            return Ok(k);
        }
        let space = per_mille(self.quad(k), amount);
        // The first width belongs to the characters that do not exist.
        for at in self.fnt(k).width_base + 1..self.fnt(k).height_base {
            let width = self.font_info.get(at).int();
            self.font_info.set(at, Word::of_int(width + space));
        }
        self.fnt_mut(k).name = self.derived_name(name, amount, "ls");
        let micro = self.micro_mut(k);
        micro.letter_space = Some(amount);
        micro.base_font = f;
        Ok(k)
    }

    /// The name of a font that is made from the font called `name`.
    fn derived_name(&mut self, name: i32, amount: i32, unit: &str) -> i32 {
        let old_setting = self.selector;
        self.selector = NEW_STRING;
        self.print(name);
        if amount > 0 {
            self.print_char(i32::from(b'+'));
        }
        self.print_int(amount);
        self.print_s(unit);
        self.selector = old_setting;
        self.make_string()
    }

    /// A new font with the metrics of font `f` as they are now.
    fn duplicate_font(&mut self, f: i32) -> R<i32> {
        let mut font = self.fnt(f).clone();
        // The null font has no character table and starts with its (empty) widths.
        let start = if font.bc > font.ec {
            font.width_base
        } else {
            font.char_base + font.bc
        };
        let len = font.param_base + font.params + 1 - start;
        if self.font_ptr == FONT_MAX {
            return self.overflow("maximum internal font number (font_max)", FONT_MAX);
        }
        if len > FONT_MEM_SIZE - self.fmem_ptr {
            return self.overflow("font memory", FONT_MEM_SIZE);
        }
        self.font_info.ensure(self.fmem_ptr + len);
        for k in 0..len {
            let word = self.font_info.get(start + k);
            self.font_info.set(self.fmem_ptr + k, word);
        }
        let offset = self.fmem_ptr - start;
        for base in [
            &mut font.char_base,
            &mut font.width_base,
            &mut font.height_base,
            &mut font.depth_base,
            &mut font.italic_base,
            &mut font.lig_kern_base,
            &mut font.kern_base,
            &mut font.exten_base,
            &mut font.param_base,
        ] {
            *base += offset;
        }
        if font.bchar_label != NON_ADDRESS {
            font.bchar_label += offset;
        }
        // The metrics may differ from the file, so a DVI driver should not compare.
        font.check = Word::ZERO;
        font.glue = NULL;
        font.used = false;
        font.micro = None;
        self.fmem_ptr += len;
        self.font_ptr += 1;
        let fonts = Arc::make_mut(&mut self.fonts);
        fonts.truncate(self.font_ptr as usize);
        fonts.push(font);
        Ok(self.font_ptr)
    }

    // --- font expansion -------------------------------------------------------------

    /// An error after which pdfTeX does not go on.
    pub(crate) fn fatal_pdf_error<T>(&mut self, place: &str, message: &str) -> R<T> {
        self.normalize_selector()?;
        self.print_err("pdfTeX error (");
        self.print_s(place);
        self.print_s("): ");
        self.print_s(message);
        self.help(&[]);
        self.succumb(None)
    }

    /// `\pdffontexpand`
    pub(crate) fn expand_font(&mut self) -> R {
        self.scan_font_ident()?;
        let f = self.cur_val;
        if f == NULL_FONT {
            return self.fatal_expansion_error("invalid font identifier");
        }
        self.scan_optional_equals()?;
        let stretch = self.scan_expansion(MAX_EXPANSION)?;
        let shrink = self.scan_expansion(MAX_EXPANSION)?;
        let step = self.scan_expansion(MAX_EXPANSION_STEP)?;
        if step == 0 {
            return self.fatal_expansion_error("invalid step");
        }
        let (stretch, shrink) = (stretch - stretch % step, shrink - shrink % step);
        if stretch == 0 && shrink == 0 {
            return self.fatal_expansion_error("invalid limit(s)");
        }
        let auto_expand = self.scan_keyword("autoexpand")?;
        if auto_expand {
            self.scan_optional_space()?;
        }
        if self.is_expandable(f) {
            return self.check_same_expansion(f, stretch, shrink, step, auto_expand);
        }
        self.set_expansion(f, stretch, shrink, step, auto_expand)?;
        // The glyphs of a letterspaced font come from the original font, so pdfTeX
        // expands that one, too. It does not mind what was set before.
        let micro = self.micro_mut(f);
        if micro.letter_space.is_some() {
            let base = micro.base_font;
            self.set_expansion(base, stretch, shrink, step, auto_expand)?;
        }
        Ok(())
    }

    fn set_expansion(
        &mut self,
        f: i32,
        stretch: i32,
        shrink: i32,
        step: i32,
        auto_expand: bool,
    ) -> R {
        let micro = self.micro_mut(f);
        micro.stretch = stretch;
        micro.shrink = shrink;
        micro.step = step;
        micro.auto_expand = auto_expand;
        // The widths at the limits are needed as soon as a line is stretched.
        let stretch_font = self.expanded_font(f, stretch)?;
        let shrink_font = self.expanded_font(f, -shrink)?;
        let micro = self.micro_mut(f);
        micro.stretch_font = stretch_font;
        micro.shrink_font = shrink_font;
        Ok(())
    }

    fn scan_expansion(&mut self, limit: i32) -> R<i32> {
        self.scan_int()?;
        Ok(self.cur_val.clamp(0, limit))
    }

    fn fatal_expansion_error<T>(&mut self, message: &str) -> R<T> {
        self.fatal_pdf_error("font expansion", message)
    }

    /// A second `\pdffontexpand` for a font is allowed if it changes nothing.
    fn check_same_expansion(
        &mut self,
        f: i32,
        stretch: i32,
        shrink: i32,
        step: i32,
        auto_expand: bool,
    ) -> R {
        let micro = self.micro_mut(f);
        let (old_step, old_auto_expand) = (micro.step, micro.auto_expand);
        // The limits are those of the instances, which may not have been found.
        let limits = [micro.stretch_font, micro.shrink_font].map(|k| self.expand_ratio(k));
        let difference = if old_step != step {
            "expansion step"
        } else if limits[0] != stretch {
            "stretch limit"
        } else if limits[1] != -shrink {
            "shrink limit"
        } else if old_auto_expand != auto_expand {
            "auto expansion value"
        } else {
            return Ok(());
        };
        self.fatal_expansion_error(&format!(
            "font has been expanded with different {difference}"
        ))
    }

    /// The instance of font `f` that is expanded by `ratio` thousandths, or
    /// `NULL_FONT` after an error.
    pub(crate) fn expanded_font(&mut self, f: i32, ratio: i32) -> R<i32> {
        if ratio == 0 {
            return Ok(f);
        }
        if let Some(k) = self.known_instance(f, ratio) {
            return Ok(k);
        }
        let k = self.new_instance(f, ratio)?;
        if k == NULL_FONT {
            return Ok(k);
        }
        let instance = self.micro_mut(k);
        instance.expand_ratio = ratio;
        instance.base_font = f;
        self.set_cs_text(FONT_ID_BASE + k, self.cs_text(FONT_ID_BASE + f));
        self.eqtb
            .set(FONT_ID_BASE + k, self.eqtb.get(FONT_ID_BASE + f));
        self.micro_mut(f).instances.push(k);
        Ok(k)
    }

    fn known_instance(&self, f: i32, ratio: i32) -> Option<i32> {
        let instances = &self.fnt(f).micro.as_ref()?.instances;
        let known = |&&k: &&i32| self.expand_ratio(k) == ratio;
        instances.iter().find(known).copied()
    }

    /// Finds, calculates or loads an instance of a font. If there is a font with the
    /// right name, pdfTeX uses it, unless it comes from a copy: then only the copy
    /// can use it. So a copy shares the instances of the original font, and fonts
    /// from a format use the instances there.
    fn new_instance(&mut self, f: i32, ratio: i32) -> R<i32> {
        let (area, size) = (self.fnt(f).area, self.fnt(f).size);
        let name = self.derived_name(self.fnt(f).name, ratio, "");
        let is_usable = |&k: &i32| {
            let font = self.fnt(k);
            font.size == size && !self.is_copied_font(k) && self.str_eq_str(font.name, name)
        };
        if let Some(k) = (FONT_BASE + 1..=self.font_ptr).find(is_usable) {
            self.flush_string();
            return Ok(k);
        }
        if matches!(&self.fnt(f).micro, Some(micro) if micro.auto_expand) {
            let k = self.scaled_font(f, ratio)?;
            self.fnt_mut(k).name = name;
            self.micro_mut(k).is_copy = self.is_copied_font(f);
            return Ok(k);
        }
        self.read_font_info(NULL_CS, name, area, size)
    }

    fn is_copied_font(&self, f: i32) -> bool {
        matches!(&self.fnt(f).micro, Some(micro) if micro.is_copy)
    }

    /// Font `f` with its horizontal dimensions multiplied by the expansion.
    fn scaled_font(&mut self, f: i32, ratio: i32) -> R<i32> {
        let k = self.duplicate_font(f)?;
        for at in horizontal_dimensions(self.fnt(k)).into_iter().flatten() {
            let value = per_mille(self.font_info.get(at).int(), 1000 + ratio);
            self.font_info.set(at, Word::of_int(value));
        }
        Ok(k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousandths_are_rounded() {
        assert_eq!(per_mille(655360, 1020), 668467);
        assert_eq!(per_mille(500, 1), 1);
        assert_eq!(per_mille(-500, 1), -1);
        assert_eq!(per_mille(499, 1), 0);
        assert_eq!(per_mille(999, -1), 0);
        assert_eq!(per_mille(1001, -1), -1);
        assert_eq!(per_mille(MAX_DIMEN, 2000), MAX_DIMEN);
    }
}
