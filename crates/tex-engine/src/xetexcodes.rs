//! Command codes of the primitives that only XeTeX has, and the list of its primitives.
//!
//! What both programs have is in `extcodes`; some of it has another name in XeTeX.

use std::sync::OnceLock;

use crate::charcodes::CLASS_BASE;
use crate::constants::*;
use crate::extcodes::*;
use crate::mathbuild::ACTIVE_MATH_CODE;
use crate::state::Program;

/// `last_item`
pub const XETEX_VERSION_CODE: i32 = 100;
#[cfg(feature = "opentype")]
pub const XETEX_PDF_PAGE_COUNT: i32 = 130;
/// The value of `\XeTeXversion`.
pub const XETEX_VERSION: i32 = 0;

/// `convert`
pub const XETEX_REVISION_CODE: i32 = 100;
/// The characters of `\XeTeXrevision`.
pub const XETEX_REVISION: &str = ".999995";
pub const UCHAR_CODE: i32 = 105;
pub const UCHARCAT_CODE: i32 = 106;

/// Extended math codes store eight family bits, three class bits and
/// 21 character bits. The active code cannot collide with a character.
pub const UMATHCODENUM: i32 = MATH_CODE_BASE + 1;
pub const UMATHCODE: i32 = MATH_CODE_BASE + 2;
pub const ACTIVE_UMATH: i32 = 0x1fffff;
pub const UDELCODE: i32 = DEL_CODE_BASE + 1;
pub const UDELCODENUM: i32 = DEL_CODE_BASE + 2;
pub const EXTENDED_DELIMITER: i32 = 1 << 30;
pub const UNICODE_MATH_FIELDS: i32 = 1;
pub const UMATHCHAR: i32 = 100;
pub const UMATHCHARNUM: i32 = 101;

// A MATH_GIVEN entry holds either a classic 15-bit value or a packed
// Unicode value. Move only the overlapping values into an unused range
// above the last Unicode scalar. This preserves the existing command
// numbers and keeps even identical glyphs distinguishable by \ifx.
const GIVEN_TAG: i32 = 0x110000;

pub fn encode_given(code: i32) -> i32 {
    if (0..=0x7fff).contains(&code) {
        code | GIVEN_TAG
    } else {
        code
    }
}

pub fn decode_given(code: i32) -> i32 {
    if code & !0x7fff == GIVEN_TAG {
        code & 0x7fff
    } else {
        code
    }
}

pub fn extend_math(code: i32) -> i32 {
    if code == ACTIVE_MATH_CODE {
        ACTIVE_UMATH
    } else {
        ((code & 0xf00) << 16) | ((code & 0x7000) << 9) | (code & 255)
    }
}

pub fn classic_math(code: i32) -> Option<i32> {
    if code == ACTIVE_UMATH {
        Some(ACTIVE_MATH_CODE)
    } else if code & 0x1fffff > 255 || (code as u32 >> 24) > 15 {
        None
    } else {
        Some(((code >> 9) & 0x7000) | ((code >> 16) & 0xf00) | (code & 255))
    }
}

/// `extension`
pub const INPUT_ENCODING_CODE: i32 = 103;
pub const DEFAULT_ENCODING_CODE: i32 = 104;
#[cfg(feature = "opentype")]
pub const XETEX_PIC_FILE: i32 = 105;
#[cfg(feature = "opentype")]
pub const XETEX_PDF_FILE: i32 = 106;
#[cfg(feature = "opentype")]
pub const XETEX_GLYPH: i32 = 107;
#[cfg(feature = "opentype")]
pub const XETEX_LINEBREAK_LOCALE: i32 = 108;

/// The primitives of pdfTeX that XeTeX has under another name.
const RENAMED: [(&str, &str); 16] = [
    ("ifpdfprimitive", "ifprimitive"),
    ("pdfcreationdate", "creationdate"),
    ("pdfelapsedtime", "elapsedtime"),
    ("pdffiledump", "filedump"),
    ("pdffilemoddate", "filemoddate"),
    ("pdffilesize", "filesize"),
    ("pdfmdfivesum", "mdfivesum"),
    ("pdfnormaldeviate", "normaldeviate"),
    ("pdfprimitive", "primitive"),
    ("pdfprotrudechars", "XeTeXprotrudechars"),
    ("pdfrandomseed", "randomseed"),
    ("pdfresettimer", "resettimer"),
    ("pdfsetrandomseed", "setrandomseed"),
    ("pdfshellescape", "shellescape"),
    ("pdfstrcmp", "strcmp"),
    ("pdfuniformdeviate", "uniformdeviate"),
];

/// The other primitives with `pdf` in the name that XeTeX has.
const KEPT: [&str; 5] = [
    "pdflastxpos",
    "pdflastypos",
    "pdfpageheight",
    "pdfpagewidth",
    "pdfsavepos",
];

/// Primitives of pdfTeX without `pdf` in the name that XeTeX does not have.
const DROPPED: [&str; 9] = [
    "efcode",
    "knaccode",
    "knbccode",
    "knbscode",
    "letterspacefont",
    "quitvmode",
    "shbscode",
    "stbscode",
    "tagcode",
];

const XETEX_PRIMITIVES: &[Primitive] = &[
    ("XeTeXversion", LAST_ITEM, XETEX_VERSION_CODE),
    ("XeTeXrevision", CONVERT, XETEX_REVISION_CODE),
    ("XeTeXdelcode", DEF_CODE, UDELCODE),
    ("XeTeXdelcodenum", DEF_CODE, UDELCODENUM),
    ("XeTeXdelimiter", DELIM_NUM, UNICODE_MATH_FIELDS),
    ("XeTeXradical", RADICAL, UNICODE_MATH_FIELDS),
    ("XeTeXmathaccent", MATH_ACCENT, UNICODE_MATH_FIELDS),
    ("Udelcode", DEF_CODE, UDELCODE),
    ("Udelcodenum", DEF_CODE, UDELCODENUM),
    ("Udelimiter", DELIM_NUM, UNICODE_MATH_FIELDS),
    ("Uradical", RADICAL, UNICODE_MATH_FIELDS),
    ("Umathaccent", MATH_ACCENT, UNICODE_MATH_FIELDS),
    ("XeTeXmathchar", MATH_CHAR_NUM, UMATHCHAR),
    ("XeTeXmathcharnum", MATH_CHAR_NUM, UMATHCHARNUM),
    ("XeTeXmathchardef", SHORTHAND_DEF, UMATHCHAR),
    ("XeTeXmathcharnumdef", SHORTHAND_DEF, UMATHCHARNUM),
    ("Umathchar", MATH_CHAR_NUM, UMATHCHAR),
    ("Umathcharnum", MATH_CHAR_NUM, UMATHCHARNUM),
    ("Umathchardef", SHORTHAND_DEF, UMATHCHAR),
    ("Umathcharnumdef", SHORTHAND_DEF, UMATHCHARNUM),
    ("XeTeXmathcode", DEF_CODE, UMATHCODE),
    ("XeTeXmathcodenum", DEF_CODE, UMATHCODENUM),
    ("Umathcode", DEF_CODE, UMATHCODE),
    ("Umathcodenum", DEF_CODE, UMATHCODENUM),
    ("Uchar", CONVERT, UCHAR_CODE),
    ("Ucharcat", CONVERT, UCHARCAT_CODE),
    ("XeTeXinputencoding", EXTENSION, INPUT_ENCODING_CODE),
    ("XeTeXdefaultencoding", EXTENSION, DEFAULT_ENCODING_CODE),
    #[cfg(feature = "opentype")]
    ("XeTeXglyph", EXTENSION, XETEX_GLYPH),
    #[cfg(feature = "opentype")]
    ("XeTeXlinebreaklocale", EXTENSION, XETEX_LINEBREAK_LOCALE),
    #[cfg(feature = "opentype")]
    ("XeTeXpicfile", EXTENSION, XETEX_PIC_FILE),
    #[cfg(feature = "opentype")]
    ("XeTeXpdffile", EXTENSION, XETEX_PDF_FILE),
    #[cfg(feature = "opentype")]
    ("XeTeXpdfpagecount", LAST_ITEM, XETEX_PDF_PAGE_COUNT),
    ("XeTeXcharclass", DEF_CODE, CLASS_BASE),
    (
        "XeTeXinterchartoks",
        TOKS_REGISTER,
        crate::charcodes::INTER_CHAR_BASE,
    ),
    (
        "XeTeXlinebreakskip",
        ASSIGN_GLUE,
        GLUE_BASE + XETEX_LINEBREAK_SKIP_CODE,
    ),
    (
        "XeTeXlinebreakpenalty",
        ASSIGN_INT,
        INT_BASE + XETEX_LINEBREAK_PENALTY_CODE,
    ),
    (
        "XeTeXuseglyphmetrics",
        ASSIGN_INT,
        INT_BASE + XETEX_USE_GLYPH_METRICS_CODE,
    ),
    (
        "XeTeXinterchartokenstate",
        ASSIGN_INT,
        INT_BASE + XETEX_INTER_CHAR_TOKEN_STATE_CODE,
    ),
    (
        "XeTeXdashbreakstate",
        ASSIGN_INT,
        INT_BASE + XETEX_DASH_BREAK_STATE_CODE,
    ),
    (
        "XeTeXinputnormalization",
        ASSIGN_INT,
        INT_BASE + XETEX_INPUT_NORMALIZATION_CODE,
    ),
    (
        "XeTeXtracingfonts",
        ASSIGN_INT,
        INT_BASE + XETEX_TRACING_FONTS_CODE,
    ),
    (
        "XeTeXinterwordspaceshaping",
        ASSIGN_INT,
        INT_BASE + XETEX_INTERWORD_SPACE_SHAPING_CODE,
    ),
    (
        "XeTeXgenerateactualtext",
        ASSIGN_INT,
        INT_BASE + XETEX_GENERATE_ACTUAL_TEXT_CODE,
    ),
    (
        "XeTeXhyphenatablelength",
        ASSIGN_INT,
        INT_BASE + XETEX_HYPHENATABLE_LENGTH_CODE,
    ),
    (
        "XeTeXupwardsmode",
        ASSIGN_INT,
        INT_BASE + XETEX_UPWARDS_MODE_CODE,
    ),
    (
        "suppressfontnotfounderror",
        ASSIGN_INT,
        INT_BASE + SUPPRESS_FONT_NOT_FOUND_ERROR_CODE,
    ),
];

/// The primitives that `program` has besides those of the book.
pub fn extended_primitives(program: Program) -> &'static [Primitive] {
    static XETEX: OnceLock<Vec<Primitive>> = OnceLock::new();
    match program {
        Program::PdfTex => EXT_PRIMITIVES,
        #[cfg(feature = "luatex")]
        Program::LuaTex => crate::luatex::primitives(),
        Program::XeTex => XETEX.get_or_init(|| {
            let shared = EXT_PRIMITIVES
                .iter()
                .filter_map(|&(name, command, operand)| {
                    if let Some(&(_, new)) = RENAMED.iter().find(|&&(old, _)| old == name) {
                        return Some((new, command, operand));
                    }
                    let of_pdftex = name.starts_with("pdf") || name.starts_with("ifpdf");
                    let has = KEPT.contains(&name) || !of_pdftex && !DROPPED.contains(&name);
                    has.then_some((name, command, operand))
                });
            let new = XETEX_PRIMITIVES.iter().copied();
            #[cfg(feature = "opentype")]
            let new = new.chain(crate::nativefont::PRIMITIVES.iter().copied());
            shared.chain(new).collect()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xetex_has_its_own_names() {
        let primitives = extended_primitives(Program::XeTex);
        let mut names: Vec<_> = primitives.iter().map(|p| p.0).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), primitives.len());
        let has = |name| names.binary_search(&name).is_ok();
        assert!(["strcmp", "Uchar", "pdfsavepos"].map(has) == [true; 3]);
        assert!(["pdfstrcmp", "pdfliteral", "tagcode"].map(has) == [false; 3]);
        let known = |name| EXT_PRIMITIVES.iter().any(|primitive| primitive.0 == name);
        assert!(RENAMED.iter().all(|&(old, _)| known(old)));
        assert!(KEPT.into_iter().chain(DROPPED).all(known));
    }
}
