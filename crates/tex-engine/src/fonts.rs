//! Font metric data (part 30): loading of TFM files, `\fontdimen`, and
//! character nodes.

use std::sync::Arc;

use crate::constants::*;
use crate::host::FileKind;
use crate::state::*;
use crate::strings::EMPTY_STRING;

/// Most words of font data that a job may use, the default of TeX Live. The
/// table itself grows on demand.
pub(crate) const FONT_MEM_SIZE: i32 = 8_000_000;

/// Why a font was not loaded.
enum Reject {
    /// Label `bad_tfm`: the metric file is malformed.
    Bad,
    /// 567
    NoRoom,
}

/// The TFM file; `fget` and `fbyte` are combined, because `get` always comes
/// before the next access. Reading past the end is an error.
struct TfmReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl TfmReader<'_> {
    // 564
    fn byte(&mut self) -> Result<i32, Reject> {
        let byte = *self.data.get(self.pos).ok_or(Reject::Bad)?;
        self.pos += 1;
        Ok(i32::from(byte))
    }

    fn sixteen(&mut self) -> Result<i32, Reject> {
        let high = self.byte()?;
        if high > 127 {
            return Err(Reject::Bad);
        }
        Ok(high * 0o400 + self.byte()?)
    }

    fn four(&mut self) -> Result<(i32, i32, i32, i32), Reject> {
        Ok((self.byte()?, self.byte()?, self.byte()?, self.byte()?))
    }
}

/// The factors of section 571 for conversion of a `fix_word`.
struct Scale {
    z: i32,
    alpha: i32,
    beta: i32,
}

impl Scale {
    // 572
    fn new(mut z: Scaled) -> Self {
        let mut alpha = 16;
        while z >= 0o40000000 {
            z /= 2;
            alpha += alpha;
        }
        Scale {
            z,
            beta: 256 / alpha,
            alpha: alpha * z,
        }
    }

    // 571
    fn store_scaled(&self, tfm: &mut TfmReader) -> Result<Scaled, Reject> {
        let (a, b, c, d) = tfm.four()?;
        let sw = ((d * self.z / 0o400 + c * self.z) / 0o400 + b * self.z) / self.beta;
        match a {
            0 => Ok(sw),
            255 => Ok(sw - self.alpha),
            _ => Err(Reject::Bad),
        }
    }
}

impl Engine {
    /// 577
    pub fn scan_font_ident(&mut self) -> R {
        // 406
        loop {
            self.get_x_token()?;
            if self.cur_cmd != SPACER {
                break;
            }
        }
        let f = if self.cur_cmd == DEF_FONT {
            self.cur_font()
        } else if self.cur_cmd == SET_FONT {
            self.cur_chr
        } else if self.cur_cmd == DEF_FAMILY {
            let p = self.scan_family_place(self.cur_chr)?;
            self.entry(p).equiv
        } else {
            self.print_err("Missing font identifier");
            self.help(&[
                "I was looking for a control sequence whose",
                "current meaning has been defined by \\font.",
            ]);
            self.back_error()?;
            NULL_FONT
        };
        self.cur_val = f;
        Ok(())
    }

    /// 578: sets `cur_val` to a location in `font_info`. The location `fmem_ptr`
    /// (after an error) is valid as well.
    pub fn find_font_dimen(&mut self, writing: bool) -> R {
        self.scan_int()?;
        let n = self.cur_val;
        self.scan_font_ident()?;
        let f = self.cur_val;
        if n <= 0 {
            self.cur_val = self.fmem_ptr;
        } else {
            let glue = self.fnt(f).glue;
            if writing && n <= SPACE_SHRINK_CODE && n >= SPACE_CODE && glue != NULL {
                self.delete_glue_ref(glue);
                self.fnt_mut(f).glue = NULL;
            }
            if n > self.fnt(f).params {
                if f < self.font_ptr {
                    self.cur_val = self.fmem_ptr;
                } else {
                    // 580
                    let more = n - self.fnt(f).params;
                    if more > FONT_MEM_SIZE - self.fmem_ptr {
                        return self.overflow("font memory", FONT_MEM_SIZE);
                    }
                    self.font_info.ensure(self.fmem_ptr + more);
                    for k in self.fmem_ptr..self.fmem_ptr + more {
                        self.font_info.set(k, Word::of_int(0));
                    }
                    self.fmem_ptr += more;
                    self.fnt_mut(f).params = n;
                    self.cur_val = self.fmem_ptr - 1;
                }
            } else {
                self.cur_val = n + self.fnt(f).param_base;
            }
        }
        // 579
        if self.cur_val == self.fmem_ptr {
            self.font_info.ensure(self.fmem_ptr);
            self.print_err("Font ");
            self.print_esc_num(self.font_id_text(f));
            self.print_s(" has only ");
            self.print_int(self.fnt(f).params);
            self.print_s(" fontdimen parameters");
            self.help(&[
                "To increase the number of font parameters, you must",
                "use \\fontdimen immediately after the \\font is loaded.",
            ]);
            self.error()?;
        }
        Ok(())
    }

    /// 560: loads the metric file of font `nom` in area `aire`. `u` is the
    /// identifier of the font, `s` the size, or minus the scale factor. Returns the
    /// new internal font number, or `NULL_FONT` after an error.
    pub fn read_font_info(&mut self, u: i32, nom: i32, aire: i32, s: i32) -> R<i32> {
        // 563
        self.pack_file_name(nom, aire, EMPTY_STRING);
        self.name_of_file.push_str(".tfm");
        let file =
            if self.unicode && self.name_of_file.starts_with('[') && cfg!(feature = "opentype") {
                None
            } else {
                self.open_in(FileKind::Tfm)
            };
        #[cfg(feature = "opentype")]
        if self.unicode && file.is_none() {
            // A period in a filename, an option or a fractional value is
            // part of the native font request.
            self.pack_file_name(nom, aire, self.cur_ext);
            return self.read_native_font(u, s);
        }
        let loaded = match &file {
            None => Err(Reject::Bad),
            Some(file) => {
                let mut tfm = TfmReader {
                    data: &file.data,
                    pos: 0,
                };
                self.load_tfm(&mut tfm, nom, aire, s)
            }
        };
        match loaded {
            Ok(f) => return Ok(f),
            Err(Reject::NoRoom) => {
                // 567
                self.start_font_error_message(u, nom, aire, s);
                self.print_s(" not loaded: Not enough room left");
                self.help(&[
                    "I'm afraid I won't be able to make use of this font,",
                    "because my memory for character-size data is too small.",
                    "If you're really stuck, ask a wizard to enlarge me.",
                    "Or maybe try `I\\font<same font id>=<name of loaded font>'.",
                ]);
            }
            Err(Reject::Bad) => {
                // 561
                self.start_font_error_message(u, nom, aire, s);
                if file.is_some() {
                    self.print_s(" not loadable: Bad metric (TFM) file");
                } else {
                    self.print_s(" not loadable: Metric (TFM) file not found");
                }
                self.help(&[
                    "I wasn't able to read the size data for this font,",
                    "so I will ignore the font specification.",
                    "[Wizards can fix TFM files using TFtoPL/PLtoTF.]",
                    "You might try inserting a different font spec;",
                    "e.g., type `I\\font<same font id>=<substitute font name>'.",
                ]);
            }
        }
        self.error()?;
        Ok(NULL_FONT)
    }

    /// The full request, including any extension and features, has already
    /// been packed into name_of_file.
    #[cfg(feature = "opentype")]
    pub(crate) fn read_native_font(&mut self, u: i32, s: Scaled) -> R<i32> {
        let request = self.name_of_file.clone();
        if let Some(font) = self.load_native_font(&request, s)? {
            return Ok(font);
        }
        if self.suppress_font_not_found_error() > 0 {
            return Ok(NULL_FONT);
        }
        let name = self.new_string(&request);
        self.start_font_error_message(u, name, EMPTY_STRING, s);
        self.print_s(" not loadable: Metric (TFM) file or installed font not found");
        self.help(&["I couldn't find or read the requested font."]);
        self.error()?;
        Ok(NULL_FONT)
    }

    // 561
    fn start_font_error_message(&mut self, u: i32, nom: i32, aire: i32, s: i32) {
        self.print_err("Font ");
        self.sprint_cs(u);
        self.print_char(i32::from(b'='));
        self.print_file_name(nom, aire, EMPTY_STRING);
        if s >= 0 {
            self.print_s(" at ");
            self.print_scaled(s);
            self.print_s("pt");
        } else if s != -1000 {
            self.print_s(" scaled ");
            self.print_int(-s);
        }
    }

    // 562: reads and checks the font data. The tables of the engine know the
    // font only after the last check; words above `fmem_ptr` do not matter.
    /// Parse a metric file for a read-only Lua query. Use the same TFM
    /// reader, including its validation and integer scaling, with private
    /// storage so a rejected file cannot change even the unused font words.
    #[cfg(feature = "luatex")]
    pub(crate) fn inspect_tfm<T>(
        &mut self,
        bytes: &[u8],
        size: Scaled,
        inspect: impl FnOnce(&Self, i32) -> T,
    ) -> Option<T> {
        let null = self.fnt(NULL_FONT).clone();
        let fonts = std::mem::replace(&mut self.fonts, Arc::new(vec![null]));
        let words = std::mem::take(&mut self.font_info);
        let (font, start) = (self.font_ptr, self.fmem_ptr);
        let (error, remainder) = (self.arith_error, self.remainder);
        self.font_ptr = NULL_FONT;
        self.fmem_ptr = 0;
        let mut reader = TfmReader {
            data: bytes,
            pos: 0,
        };
        let result = self
            .load_tfm(&mut reader, EMPTY_STRING, EMPTY_STRING, size)
            .ok()
            .map(|id| inspect(self, id));
        self.fonts = fonts;
        self.font_info = words;
        self.font_ptr = font;
        self.fmem_ptr = start;
        self.arith_error = error;
        self.remainder = remainder;
        result
    }

    fn load_tfm(
        &mut self,
        tfm: &mut TfmReader,
        nom: i32,
        aire: i32,
        s: Scaled,
    ) -> Result<i32, Reject> {
        const BAD: Result<i32, Reject> = Err(Reject::Bad);

        // 565
        let mut lf = tfm.sixteen()?;
        let mut lh = tfm.sixteen()?;
        let mut bc = tfm.sixteen()?;
        let mut ec = tfm.sixteen()?;
        if bc > ec + 1 || ec > 255 {
            return BAD;
        }
        if bc > 255 {
            bc = 1;
            ec = 0;
        }
        let nw = tfm.sixteen()?;
        let nh = tfm.sixteen()?;
        let nd = tfm.sixteen()?;
        let ni = tfm.sixteen()?;
        let nl = tfm.sixteen()?;
        let nk = tfm.sixteen()?;
        let ne = tfm.sixteen()?;
        let np = tfm.sixteen()?;
        if lf != 6 + lh + (ec - bc + 1) + nw + nh + nd + ni + nl + nk + ne + np {
            return BAD;
        }
        if nw == 0 || nh == 0 || nd == 0 || ni == 0 {
            return BAD;
        }

        // 566
        lf = lf - 6 - lh;
        if np < 7 {
            lf = lf + 7 - np;
        }
        let fmem_ptr = self.fmem_ptr;
        if self.font_ptr == FONT_MAX || fmem_ptr + lf > FONT_MEM_SIZE {
            return Err(Reject::NoRoom);
        }
        self.font_info.ensure(fmem_ptr + lf);
        let f = self.font_ptr + 1;
        let char_base = fmem_ptr - bc;
        let width_base = char_base + ec + 1;
        let height_base = width_base + nw;
        let depth_base = height_base + nh;
        let italic_base = depth_base + nd;
        let lig_kern_base = italic_base + ni;
        let kern_base = lig_kern_base + nl - KERN_BASE_OFFSET;
        let exten_base = kern_base + KERN_BASE_OFFSET + nk;
        let param_base = exten_base + ne;

        // 568
        if lh < 2 {
            return BAD;
        }
        let (a, b, c, d) = tfm.four()?;
        let check = Word::qqqq(a, b, c, d);
        let mut z = tfm.sixteen()?;
        z = z * 0o400 + tfm.byte()?;
        z = z * 0o20 + tfm.byte()? / 0o20;
        if z < UNITY {
            return BAD;
        }
        while lh > 2 {
            tfm.four()?;
            lh -= 1;
        }
        let dsize = z;
        if s >= 0 {
            z = s;
        } else if s != -1000 {
            self.arith_error = false;
            z = self.xn_over_d(z, -s, 1000);
            if self.arith_error {
                self.arith_error = false;
                return BAD;
            }
        }
        // The original program would divide by zero for a size of 2048pt or more.
        if z >= 0o1000000000 {
            return BAD;
        }
        let size = z;

        // 569
        for k in fmem_ptr..width_base {
            let (a, b, c, mut d) = tfm.four()?;
            self.font_info.set(k, Word::qqqq(a, b, c, d));
            if a >= nw || b / 0o20 >= nh || b % 0o20 >= nd || c / 4 >= ni {
                return BAD;
            }
            match c % 4 {
                LIG_TAG if d >= nl => return BAD,
                EXT_TAG if d >= ne => return BAD,
                LIST_TAG => {
                    // 570
                    if d < bc || d > ec {
                        return BAD;
                    }
                    let current = k + bc - fmem_ptr;
                    while d < current {
                        let qw = self.font_info.get(char_base + d);
                        if self.char_tag(qw) != LIST_TAG {
                            break;
                        }
                        d = qw.b3();
                    }
                    if d == current {
                        return BAD;
                    }
                }
                _ => {}
            }
        }

        // 571
        let scale = Scale::new(z);
        for k in width_base..lig_kern_base {
            let sw = scale.store_scaled(tfm)?;
            self.font_info.set(k, Word::of_int(sw));
        }
        for base in [width_base, height_base, depth_base, italic_base] {
            if self.font_info.get(base).int() != 0 {
                return BAD;
            }
        }

        // 573
        let exists = |engine: &Engine, c: i32| {
            c >= bc && c <= ec && engine.char_exists(engine.font_info.get(char_base + c))
        };
        let mut bch_label = 0o77777;
        let mut bchar = NON_CHAR;
        if nl > 0 {
            let mut last = (0, 0, 0);
            for k in lig_kern_base..kern_base + KERN_BASE_OFFSET {
                let (a, b, c, d) = tfm.four()?;
                self.font_info.set(k, Word::qqqq(a, b, c, d));
                if a > 128 {
                    if 256 * c + d >= nl {
                        return BAD;
                    }
                    if a == 255 && k == lig_kern_base {
                        bchar = b;
                    }
                } else {
                    if b != bchar && !exists(self, b) {
                        return BAD;
                    }
                    if c < 128 {
                        if !exists(self, d) {
                            return BAD;
                        }
                    } else if 256 * (c - 128) + d >= nk {
                        return BAD;
                    }
                    if a < 128 && k - lig_kern_base + a + 1 >= nl {
                        return BAD;
                    }
                }
                last = (a, c, d);
            }
            let (a, c, d) = last;
            if a == 255 {
                bch_label = 256 * c + d;
            }
        }
        for k in kern_base + KERN_BASE_OFFSET..exten_base {
            let sw = scale.store_scaled(tfm)?;
            self.font_info.set(k, Word::of_int(sw));
        }

        // 574
        for k in exten_base..param_base {
            let (a, b, c, d) = tfm.four()?;
            self.font_info.set(k, Word::qqqq(a, b, c, d));
            if (a != 0 && !exists(self, a))
                || (b != 0 && !exists(self, b))
                || (c != 0 && !exists(self, c))
                || !exists(self, d)
            {
                return BAD;
            }
        }

        // 575
        for k in 1..=np {
            let value = if k == 1 {
                let mut sw = tfm.byte()?;
                if sw > 127 {
                    sw -= 256;
                }
                sw = sw * 0o400 + tfm.byte()?;
                sw = sw * 0o400 + tfm.byte()?;
                sw * 0o20 + tfm.byte()? / 0o20
            } else {
                scale.store_scaled(tfm)?
            };
            self.font_info.set(param_base + k - 1, Word::of_int(value));
        }
        for k in np + 1..=7 {
            self.font_info.set(param_base + k - 1, Word::of_int(0));
        }

        // 576
        let mut false_bchar = bchar;
        if exists(self, bchar) {
            false_bchar = NON_CHAR;
        }
        let font = Font {
            check,
            size,
            dsize,
            params: np.max(7),
            name: nom,
            area: aire,
            bc,
            ec,
            glue: NULL,
            used: false,
            hyphen_char: self.default_hyphen_char(),
            skew_char: self.default_skew_char(),
            bchar_label: if bch_label < nl {
                bch_label + lig_kern_base
            } else {
                NON_ADDRESS
            },
            bchar,
            false_bchar,
            char_base,
            width_base,
            height_base,
            depth_base,
            italic_base,
            lig_kern_base,
            kern_base,
            exten_base,
            param_base: param_base - 1,
            micro: None,
            #[cfg(feature = "opentype")]
            native: None,
        };
        let fonts = Arc::make_mut(&mut self.fonts);
        fonts.truncate(f as usize);
        fonts.push(font);
        self.fmem_ptr = fmem_ptr + lf;
        self.font_ptr = f;
        Ok(f)
    }

    /// 581
    ///
    /// With the extensions, `\tracinglostchars=2` always shows the warning on
    /// the terminal as well, and a greater value makes it an error.
    pub fn char_warning(&mut self, f: i32, c: i32) -> R {
        let extended = self.config.extended;
        let importance = self.tracing_lost_chars();
        if extended && importance > 2 {
            self.print_err("Missing character: There is no ");
            self.print_character(c);
            self.print_s(" (");
            self.print_hex(c);
            self.print_s(") in font ");
            self.slow_print(self.fnt(f).name);
            self.help(&[]);
            return self.error();
        }
        if importance > 0 {
            let old_setting = self.tracing_online();
            if extended && importance > 1 {
                self.set_int_par(TRACING_ONLINE_CODE, 1);
            }
            self.begin_diagnostic();
            self.print_nl("Missing character: There is no ");
            self.print_character(c);
            if self.unicode {
                self.print_s(" (");
                self.print_hex(c);
                self.print_char(i32::from(b')'));
            }
            self.print_s(" in font ");
            self.slow_print(self.fnt(f).name);
            self.print_char(i32::from(b'!'));
            self.end_diagnostic(false);
            self.set_int_par(TRACING_ONLINE_CODE, old_setting);
        }
        Ok(())
    }

    /// The conditional accepts both kinds of font. A native glyph cannot be
    /// represented as a character node or looked up in a TFM character table.
    pub(crate) fn test_font_char(&self, f: i32, c: i32) -> bool {
        #[cfg(feature = "opentype")]
        if let Some(instance) = &self.fnt(f).native {
            return char::from_u32(c as u32)
                .is_some_and(|c| instance.glyph_of(c) != 0 || instance.private_glyph(c).is_some());
        }
        self.font_has_char(f, c)
    }

    /// Does the character `c` exist in the TFM character table?
    #[inline]
    pub(crate) fn font_has_char(&self, f: i32, c: i32) -> bool {
        let font = self.fnt(f);
        font.bc <= c && font.ec >= c && self.char_exists(self.char_info(f, c))
    }

    /// 582: a character node, or `NULL` with a warning if the font does not have
    /// the character.
    pub fn new_character(&mut self, f: i32, c: i32) -> R<Ptr> {
        if self.font_has_char(f, c) {
            let p = self.get_avail();
            self.set_font(p, f);
            self.set_character(p, c);
            return Ok(p);
        }
        self.char_warning(f, c)?;
        Ok(NULL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts of a small TFM file; every array holds words of four bytes.
    struct Tfm {
        bc: i32,
        ec: i32,
        design_size: [u8; 4],
        char_info: Vec<[u8; 4]>,
        width: Vec<[u8; 4]>,
        lig_kern: Vec<[u8; 4]>,
        kern: Vec<[u8; 4]>,
        exten: Vec<[u8; 4]>,
        param: Vec<[u8; 4]>,
    }

    const HALF: [u8; 4] = [0, 8, 0, 0];

    impl Tfm {
        /// Two characters, `A` and `B`, of width 0.5 in a 10pt font.
        fn sample() -> Self {
            Tfm {
                bc: 65,
                ec: 66,
                design_size: [0, 0xA0, 0, 0],
                char_info: vec![[1, 0, 0, 0], [1, 0, 0, 0]],
                width: vec![[0; 4], HALF],
                lig_kern: vec![],
                kern: vec![],
                exten: vec![],
                param: vec![[0, 4, 0, 0], HALF],
            }
        }

        fn bytes(&self) -> Vec<u8> {
            let counts = [
                2,
                self.bc,
                self.ec,
                self.width.len() as i32,
                1,
                1,
                1,
                self.lig_kern.len() as i32,
                self.kern.len() as i32,
                self.exten.len() as i32,
                self.param.len() as i32,
            ];
            let words = 6 + self.ec - self.bc + 1 + 2 + counts[3..].iter().sum::<i32>();
            let mut bytes = Vec::new();
            for n in std::iter::once(words).chain(counts) {
                bytes.extend((n as u16).to_be_bytes());
            }
            bytes.extend([1, 2, 3, 4]);
            bytes.extend(self.design_size);
            let zero = vec![[0; 4]; 3];
            for part in [
                &self.char_info,
                &self.width,
                &zero,
                &self.lig_kern,
                &self.kern,
                &self.exten,
                &self.param,
            ] {
                bytes.extend(part.iter().flatten());
            }
            bytes
        }
    }

    fn engine() -> Box<Engine> {
        let mut e = Engine::blank(Config::default(), None);
        e.fmem_ptr = 7;
        e
    }

    fn load(e: &mut Engine, bytes: &[u8], s: Scaled) -> Option<i32> {
        let mut tfm = TfmReader {
            data: bytes,
            pos: 0,
        };
        e.load_tfm(&mut tfm, 300, EMPTY_STRING, s).ok()
    }

    #[test]
    fn a_good_font_is_loaded() {
        let mut e = engine();
        let mut file = Tfm::sample();
        // The boundary character is `A`; its left program is the last step.
        file.lig_kern = vec![[255, 65, 0, 1], [128, 66, 128, 0], [255, 0, 0, 1]];
        file.kern = vec![[255, 0xF8, 0, 0]];
        file.char_info[0] = [1, 0, 1, 1];
        let bytes = file.bytes();
        assert_eq!(load(&mut e, &bytes, -1000), Some(1));
        let font = e.fnt(1).clone();
        assert_eq!((font.dsize, font.size), (10 * UNITY, 10 * UNITY));
        assert_eq!((font.bc, font.ec, font.params), (65, 66, 7));
        assert_eq!((font.bchar, font.false_bchar), (65, NON_CHAR));
        assert_eq!(font.bchar_label, font.lig_kern_base + 1);
        assert_eq!(font.check, Word::qqqq(1, 2, 3, 4));
        let a = e.char_info(1, 65);
        assert_eq!(e.char_width(1, a), 5 * UNITY);
        let kern = e.font_info.get(e.lig_kern_start(1, a));
        assert_eq!(e.char_kern(1, kern), -5 * UNITY);
        // The slant does not depend on the size; missing parameters are zero.
        assert_eq!((e.slant(1), e.space(1)), (UNITY / 4, 5 * UNITY));
        assert_eq!(e.extra_space(1), 0);
        assert_eq!(e.fmem_ptr, font.param_base + 1 + 7);

        // A second font at another size follows the first.
        assert_eq!(load(&mut e, &bytes, 20 * UNITY), Some(2));
        let a = e.char_info(2, 65);
        assert_eq!(e.char_width(2, a), 10 * UNITY);
        assert_eq!(e.fnt(2).char_base + 65, font.param_base + 8);
    }

    #[test]
    fn malformed_fonts_are_rejected() {
        let mut e = engine();
        let good = Tfm::sample().bytes();
        assert_eq!(load(&mut e, &good[..good.len() - 1], -1000), None);
        assert_eq!(load(&mut e, &[], -1000), None);

        let mut check = |change: fn(&mut Tfm)| {
            let mut file = Tfm::sample();
            change(&mut file);
            assert_eq!(load(&mut e, &file.bytes(), -1000), None);
        };
        // width[0] is not zero
        check(|file| file.width[0] = HALF);
        // width index out of range
        check(|file| file.char_info[0] = [2, 0, 0, 0]);
        // a cycle of larger characters
        check(|file| {
            file.char_info[0] = [1, 0, 2, 66];
            file.char_info[1] = [1, 0, 2, 65];
        });
        // a program that runs past its end
        check(|file| file.lig_kern = vec![[0, 65, 0, 65]]);
        // a ligature that does not exist
        check(|file| file.lig_kern = vec![[128, 65, 0, 67]]);
        // a repeated piece that does not exist
        check(|file| file.exten = vec![[0, 0, 0, 0]]);
        // a design size below 1pt
        check(|file| file.design_size = [0, 0x0F, 0xFF, 0xFF]);
        // a dimension of 16 design sizes
        check(|file| file.width[1] = [1, 0, 0, 0]);
        assert_eq!((e.font_ptr, e.fmem_ptr), (0, 7));
    }

    #[test]
    fn scaling_is_exact_for_large_sizes() {
        // Sizes around 2^23, where the halving starts, and the largest one.
        for z in [0o40000000 - 1, 0o40000000, 0o777777777] {
            let scale = Scale::new(z);
            let fix = |bytes: [u8; 4]| {
                let mut tfm = TfmReader {
                    data: &bytes,
                    pos: 0,
                };
                scale.store_scaled(&mut tfm).ok()
            };
            assert!(scale.z < 0o40000000);
            assert_eq!(scale.alpha / scale.z * scale.beta, 256);
            assert_eq!(fix([0, 0, 0, 0]), Some(0));
            assert_eq!(fix([0, 0x10, 0, 0]), Some(16 * scale.z / scale.beta));
            assert_eq!(
                fix([255, 0xF0, 0, 0]),
                Some(240 * scale.z / scale.beta - scale.alpha)
            );
            assert_eq!(fix([1, 0, 0, 0]), None);
        }
    }
}
