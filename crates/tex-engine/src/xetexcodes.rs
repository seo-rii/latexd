//! Command codes of the primitives that only XeTeX has, and the list of its primitives.
//!
//! What both programs have is in `extcodes`; some of it has another name in XeTeX.

use std::sync::OnceLock;

use crate::charcodes::CLASS_BASE;
use crate::constants::*;
use crate::extcodes::*;
use crate::state::Program;

/// `last_item`
pub const XETEX_VERSION_CODE: i32 = 100;
/// The value of `\XeTeXversion`.
pub const XETEX_VERSION: i32 = 0;

/// `convert`
pub const XETEX_REVISION_CODE: i32 = 100;
/// The characters of `\XeTeXrevision`.
pub const XETEX_REVISION: &str = ".999995";
pub const UCHAR_CODE: i32 = 105;
pub const UCHARCAT_CODE: i32 = 106;

/// `extension`
pub const INPUT_ENCODING_CODE: i32 = 103;
pub const DEFAULT_ENCODING_CODE: i32 = 104;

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
    ("Uchar", CONVERT, UCHAR_CODE),
    ("Ucharcat", CONVERT, UCHARCAT_CODE),
    ("XeTeXinputencoding", EXTENSION, INPUT_ENCODING_CODE),
    ("XeTeXdefaultencoding", EXTENSION, DEFAULT_ENCODING_CODE),
    ("XeTeXcharclass", DEF_CODE, CLASS_BASE),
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
