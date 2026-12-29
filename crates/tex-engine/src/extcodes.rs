//! Command codes of the e-TeX and pdfTeX primitives.
//!
//! They extend existing command codes with new modifier values, so the main
//! control table of TeX stays as it is. `EXT_PRIMITIVES` is the only list of the
//! names; both `init_prim` and `print_cmd_chr` read it.
#![allow(dead_code)]

use crate::constants::*;
use crate::state::Program;
use crate::xetexcodes::extended_primitives;

// --- last_item: read-only quantities ---------------------------------------
// Values 10 to 39 are integers, 40 to 59 dimensions, 60 to 63 expressions and
// glue conversions with an operand.
pub const LAST_NODE_TYPE_CODE: i32 = 10;
pub const ETEX_VERSION_CODE: i32 = 11;
/// The value of `\eTeXversion`.
pub const ETEX_VERSION: i32 = 2;
pub const CURRENT_GROUP_LEVEL_CODE: i32 = 12;
pub const CURRENT_GROUP_TYPE_CODE: i32 = 13;
pub const CURRENT_IF_LEVEL_CODE: i32 = 14;
pub const CURRENT_IF_TYPE_CODE: i32 = 15;
pub const CURRENT_IF_BRANCH_CODE: i32 = 16;
pub const GLUE_STRETCH_ORDER_CODE: i32 = 17;
pub const GLUE_SHRINK_ORDER_CODE: i32 = 18;
pub const PDFTEX_VERSION_CODE: i32 = 19;
pub const PDF_LAST_OBJ_CODE: i32 = 20;
pub const PDF_LAST_XFORM_CODE: i32 = 21;
pub const PDF_LAST_XIMAGE_CODE: i32 = 22;
pub const PDF_LAST_XIMAGE_PAGES_CODE: i32 = 23;
pub const PDF_LAST_ANNOT_CODE: i32 = 24;
pub const PDF_LAST_X_POS_CODE: i32 = 25;
pub const PDF_LAST_Y_POS_CODE: i32 = 26;
pub const PDF_RETVAL_CODE: i32 = 27;
pub const PDF_LAST_XIMAGE_COLORDEPTH_CODE: i32 = 28;
pub const ELAPSED_TIME_CODE: i32 = 29;
pub const PDF_SHELL_ESCAPE_CODE: i32 = 30;
pub const RANDOM_SEED_CODE: i32 = 31;
pub const PDF_LAST_LINK_CODE: i32 = 32;
pub const FONT_CHAR_WD_CODE: i32 = 40;
pub const FONT_CHAR_HT_CODE: i32 = 41;
pub const FONT_CHAR_DP_CODE: i32 = 42;
pub const FONT_CHAR_IC_CODE: i32 = 43;
pub const PAR_SHAPE_LENGTH_CODE: i32 = 44;
pub const PAR_SHAPE_INDENT_CODE: i32 = 45;
pub const PAR_SHAPE_DIMEN_CODE: i32 = 46;
pub const GLUE_STRETCH_CODE: i32 = 47;
pub const GLUE_SHRINK_CODE: i32 = 48;
pub const MU_TO_GLUE_CODE: i32 = 50;
pub const GLUE_TO_MU_CODE: i32 = 51;
/// `EXPR_CODE + INT_VAL` to `EXPR_CODE + MU_VAL`.
pub const EXPR_CODE: i32 = 60;

// --- convert: expandable commands that give characters ---------------------
pub const ETEX_REVISION_CODE: i32 = 10;
/// The characters of `\eTeXrevision`.
pub const ETEX_REVISION: &str = ".6";
pub const PDFTEX_REVISION_CODE: i32 = 11;
pub const PDFTEX_BANNER_CODE: i32 = 12;
pub const PDF_FONT_NAME_CODE: i32 = 13;
pub const PDF_FONT_OBJNUM_CODE: i32 = 14;
pub const PDF_FONT_SIZE_CODE: i32 = 15;
pub const PDF_PAGE_REF_CODE: i32 = 16;
pub const PDF_XFORM_NAME_CODE: i32 = 17;
pub const PDF_ESCAPE_STRING_CODE: i32 = 18;
pub const PDF_ESCAPE_NAME_CODE: i32 = 19;
pub const LEFT_MARGIN_KERN_CODE: i32 = 20;
pub const RIGHT_MARGIN_KERN_CODE: i32 = 21;
pub const PDF_STRCMP_CODE: i32 = 22;
pub const PDF_COLORSTACK_INIT_CODE: i32 = 23;
pub const PDF_ESCAPE_HEX_CODE: i32 = 24;
pub const PDF_UNESCAPE_HEX_CODE: i32 = 25;
pub const PDF_CREATION_DATE_CODE: i32 = 26;
pub const PDF_FILE_MOD_DATE_CODE: i32 = 27;
pub const PDF_FILE_SIZE_CODE: i32 = 28;
pub const PDF_MDFIVE_SUM_CODE: i32 = 29;
pub const PDF_FILE_DUMP_CODE: i32 = 30;
pub const PDF_MATCH_CODE: i32 = 31;
pub const PDF_LAST_MATCH_CODE: i32 = 32;
pub const UNIFORM_DEVIATE_CODE: i32 = 33;
pub const NORMAL_DEVIATE_CODE: i32 = 34;
pub const PDF_INSERT_HT_CODE: i32 = 35;
pub const PDF_XIMAGE_BBOX_CODE: i32 = 36;
pub const EXPANDED_CODE: i32 = 37;

/// Initial value of `\pdfpxdimen`: one big point.
pub const ONE_BP: i32 = 65782;

// --- if_test -----------------------------------------------------------------
/// Added to the code of a test that `\unless` reverses.
pub const UNLESS_CODE: i32 = 32;
pub const IF_DEF_CODE: i32 = 17;
pub const IF_CS_CODE: i32 = 18;
pub const IF_FONT_CHAR_CODE: i32 = 19;
pub const IF_IN_CSNAME_CODE: i32 = 20;
pub const IF_PDF_PRIMITIVE_CODE: i32 = 21;
pub const IF_PDF_ABS_NUM_CODE: i32 = 22;
pub const IF_PDF_ABS_DIM_CODE: i32 = 23;

// --- small additions to other commands -----------------------------------------
/// `the`: `\unexpanded` and `\detokenize`.
pub const UNEXPANDED_CODE: i32 = 1;
pub const DETOKENIZE_CODE: i32 = 5;
/// `xray`
pub const SHOW_GROUPS_CODE: i32 = 4;
pub const SHOW_TOKENS_CODE: i32 = 5;
pub const SHOW_IFS_CODE: i32 = 6;
/// `input`
pub const SCAN_TOKENS_CODE: i32 = 2;
/// Added to the codes of `mark` and `top_bot_mark` for `\marks`, `\topmarks`, ...
pub const MARKS_CODE: i32 = 5;
/// Name of the input level that reads the text of `\scantokens`. Smaller names
/// belong to the terminal and to `\read`, larger ones are strings.
pub const SCANNED_TEXT_NAME: i32 = 18;
/// Type of the token list `\everyeof`.
pub const EVERY_EOF_TEXT: i32 = WRITE_TEXT + 1;
/// Token list of \XeTeXinterchartoks and the character deferred behind it.
pub const INTER_CHAR_TEXT: i32 = EVERY_EOF_TEXT + 1;
pub const INTER_CHAR_BACKUP: i32 = -1;
/// `prefix`
pub const PROTECTED_CODE: i32 = 8;
/// `left_right`: `\middle` is a right noad with this subtype.
pub const MIDDLE_NOAD: i32 = 1;
/// `start_par`: `\quitvmode`
pub const QUIT_VMODE_CODE: i32 = 2;
/// `set_page_int`: `\interactionmode`
pub const INTERACTION_MODE_CODE: i32 = 2;
/// `un_vbox`: `\pagediscards`, `\splitdiscards`
pub const PAGE_DISCARDS_CODE: i32 = 2;
pub const SPLIT_DISCARDS_CODE: i32 = 3;
/// `def_font`: `\letterspacefont`, `\pdfcopyfont`
pub const LETTERSPACE_FONT_CODE: i32 = 1;
pub const COPY_FONT_CODE: i32 = 2;
/// `no_expand`: `\pdfprimitive`; `expand_after`: `\unless`
pub const PDF_PRIMITIVE_CODE: i32 = 1;
pub const UNLESS_PREFIX_CODE: i32 = 1;
/// `ignore_spaces`: `\pdfprimitive` left this mark in front of a primitive.
pub const PRIMITIVE_MARK_CODE: i32 = 1;
/// `read_to_cs`: `\readline`, `\partokenname`
pub const READ_LINE_CODE: i32 = 1;
pub const PAR_TOKEN_NAME_CODE: i32 = 2;
/// `valign`: the text direction commands of `\TeXXeT`
pub const BEGIN_L_CODE: i32 = 6;
pub const END_L_CODE: i32 = 7;
pub const BEGIN_R_CODE: i32 = 10;
pub const END_R_CODE: i32 = 11;
/// `assign_font_int`
pub const LP_CODE_BASE: i32 = 2;
pub const RP_CODE_BASE: i32 = 3;
pub const EF_CODE_BASE: i32 = 4;
pub const TAG_CODE: i32 = 5;
pub const KN_BS_CODE_BASE: i32 = 6;
pub const ST_BS_CODE_BASE: i32 = 7;
pub const SH_BS_CODE_BASE: i32 = 8;
pub const KN_BC_CODE_BASE: i32 = 9;
pub const KN_AC_CODE_BASE: i32 = 10;
pub const NO_LIG_CODE: i32 = 11;
/// `kern_node` subtype of `\marginkern` material.
/// Subtypes of kern nodes: kerns from `\pdfprependkern` and `\pdfappendkern`, and
/// the protrusion of a line into its margins.
pub const AUTO_KERN: i32 = 3;
pub const MARGIN_KERN_NODE: i32 = 40;

// --- extension: pdfTeX commands and the whatsit subtypes of the same numbers -----
pub const PDFTEX_FIRST_EXTENSION_CODE: i32 = 6;
pub const PDF_LITERAL_NODE: i32 = 6;
pub const PDF_OBJ_CODE: i32 = 7;
pub const PDF_REFOBJ_NODE: i32 = 8;
pub const PDF_XFORM_CODE: i32 = 9;
pub const PDF_REFXFORM_NODE: i32 = 10;
pub const PDF_XIMAGE_CODE: i32 = 11;
pub const PDF_REFXIMAGE_NODE: i32 = 12;
pub const PDF_ANNOT_NODE: i32 = 13;
pub const PDF_START_LINK_NODE: i32 = 14;
pub const PDF_END_LINK_NODE: i32 = 15;
pub const PDF_OUTLINE_CODE: i32 = 16;
pub const PDF_DEST_NODE: i32 = 17;
pub const PDF_THREAD_NODE: i32 = 18;
pub const PDF_START_THREAD_NODE: i32 = 19;
pub const PDF_END_THREAD_NODE: i32 = 20;
pub const PDF_SAVE_POS_NODE: i32 = 21;
pub const PDF_INFO_CODE: i32 = 22;
pub const PDF_CATALOG_CODE: i32 = 23;
pub const PDF_NAMES_CODE: i32 = 24;
pub const PDF_FONT_ATTR_CODE: i32 = 25;
pub const PDF_INCLUDE_CHARS_CODE: i32 = 26;
pub const PDF_MAP_FILE_CODE: i32 = 27;
pub const PDF_MAP_LINE_CODE: i32 = 28;
pub const PDF_TRAILER_CODE: i32 = 29;
pub const PDF_TRAILER_ID_CODE: i32 = 30;
pub const RESET_TIMER_CODE: i32 = 31;
pub const PDF_FONT_EXPAND_CODE: i32 = 32;
pub const SET_RANDOM_SEED_CODE: i32 = 33;
pub const PDF_SNAP_REF_POINT_NODE: i32 = 34;
pub const PDF_SNAP_Y_NODE: i32 = 35;
pub const PDF_SNAP_Y_COMP_NODE: i32 = 36;
pub const PDF_GLYPH_TO_UNICODE_CODE: i32 = 37;
pub const PDF_COLORSTACK_NODE: i32 = 38;
pub const PDF_SETMATRIX_NODE: i32 = 39;
pub const PDF_SAVE_NODE: i32 = 40;
pub const PDF_RESTORE_NODE: i32 = 41;
pub const PDF_NOBUILTIN_TOUNICODE_CODE: i32 = 42;
pub const PDF_INTERWORD_SPACE_ON_NODE: i32 = 43;
pub const PDF_INTERWORD_SPACE_OFF_NODE: i32 = 44;
pub const PDF_FAKE_SPACE_NODE: i32 = 45;
pub const PDF_RUNNING_LINK_OFF_NODE: i32 = 46;
pub const PDF_RUNNING_LINK_ON_NODE: i32 = 47;
pub const PDF_SPACE_FONT_CODE: i32 = 48;

/// Name, command code, modifier.
pub type Primitive = (&'static str, i32, i32);

/// Primitives that exist only in extended mode.
pub static EXT_PRIMITIVES: &[Primitive] = &[
    // e-TeX: status
    ("lastnodetype", LAST_ITEM, LAST_NODE_TYPE_CODE),
    ("eTeXversion", LAST_ITEM, ETEX_VERSION_CODE),
    ("eTeXrevision", CONVERT, ETEX_REVISION_CODE),
    ("currentgrouplevel", LAST_ITEM, CURRENT_GROUP_LEVEL_CODE),
    ("currentgrouptype", LAST_ITEM, CURRENT_GROUP_TYPE_CODE),
    ("currentiflevel", LAST_ITEM, CURRENT_IF_LEVEL_CODE),
    ("currentiftype", LAST_ITEM, CURRENT_IF_TYPE_CODE),
    ("currentifbranch", LAST_ITEM, CURRENT_IF_BRANCH_CODE),
    ("fontcharwd", LAST_ITEM, FONT_CHAR_WD_CODE),
    ("fontcharht", LAST_ITEM, FONT_CHAR_HT_CODE),
    ("fontchardp", LAST_ITEM, FONT_CHAR_DP_CODE),
    ("fontcharic", LAST_ITEM, FONT_CHAR_IC_CODE),
    ("parshapelength", LAST_ITEM, PAR_SHAPE_LENGTH_CODE),
    ("parshapeindent", LAST_ITEM, PAR_SHAPE_INDENT_CODE),
    ("parshapedimen", LAST_ITEM, PAR_SHAPE_DIMEN_CODE),
    ("gluestretchorder", LAST_ITEM, GLUE_STRETCH_ORDER_CODE),
    ("glueshrinkorder", LAST_ITEM, GLUE_SHRINK_ORDER_CODE),
    ("gluestretch", LAST_ITEM, GLUE_STRETCH_CODE),
    ("glueshrink", LAST_ITEM, GLUE_SHRINK_CODE),
    ("mutoglue", LAST_ITEM, MU_TO_GLUE_CODE),
    ("gluetomu", LAST_ITEM, GLUE_TO_MU_CODE),
    ("numexpr", LAST_ITEM, EXPR_CODE + INT_VAL),
    ("dimexpr", LAST_ITEM, EXPR_CODE + DIMEN_VAL),
    ("glueexpr", LAST_ITEM, EXPR_CODE + GLUE_VAL),
    ("muexpr", LAST_ITEM, EXPR_CODE + MU_VAL),
    // e-TeX: parameters
    ("everyeof", ASSIGN_TOKS, EVERY_EOF_LOC),
    (
        "tracingassigns",
        ASSIGN_INT,
        INT_BASE + TRACING_ASSIGNS_CODE,
    ),
    ("tracinggroups", ASSIGN_INT, INT_BASE + TRACING_GROUPS_CODE),
    ("tracingifs", ASSIGN_INT, INT_BASE + TRACING_IFS_CODE),
    (
        "tracingscantokens",
        ASSIGN_INT,
        INT_BASE + TRACING_SCAN_TOKENS_CODE,
    ),
    (
        "tracingnesting",
        ASSIGN_INT,
        INT_BASE + TRACING_NESTING_CODE,
    ),
    (
        "predisplaydirection",
        ASSIGN_INT,
        INT_BASE + PRE_DISPLAY_DIRECTION_CODE,
    ),
    ("lastlinefit", ASSIGN_INT, INT_BASE + LAST_LINE_FIT_CODE),
    (
        "savingvdiscards",
        ASSIGN_INT,
        INT_BASE + SAVING_VDISCARDS_CODE,
    ),
    (
        "savinghyphcodes",
        ASSIGN_INT,
        INT_BASE + SAVING_HYPH_CODES_CODE,
    ),
    ("TeXXeTstate", ASSIGN_INT, INT_BASE + TEXXET_STATE_CODE),
    ("interlinepenalties", SET_SHAPE, INTER_LINE_PENALTIES_LOC),
    ("clubpenalties", SET_SHAPE, CLUB_PENALTIES_LOC),
    ("widowpenalties", SET_SHAPE, WIDOW_PENALTIES_LOC),
    (
        "displaywidowpenalties",
        SET_SHAPE,
        DISPLAY_WIDOW_PENALTIES_LOC,
    ),
    // e-TeX: commands
    ("showgroups", XRAY, SHOW_GROUPS_CODE),
    ("showtokens", XRAY, SHOW_TOKENS_CODE),
    ("showifs", XRAY, SHOW_IFS_CODE),
    ("unexpanded", THE, UNEXPANDED_CODE),
    ("detokenize", THE, DETOKENIZE_CODE),
    ("interactionmode", SET_PAGE_INT, INTERACTION_MODE_CODE),
    ("middle", LEFT_RIGHT, MIDDLE_NOAD),
    ("readline", READ_TO_CS, READ_LINE_CODE),
    ("scantokens", INPUT, SCAN_TOKENS_CODE),
    ("unless", EXPAND_AFTER, UNLESS_PREFIX_CODE),
    ("ifdefined", IF_TEST, IF_DEF_CODE),
    ("ifcsname", IF_TEST, IF_CS_CODE),
    ("iffontchar", IF_TEST, IF_FONT_CHAR_CODE),
    ("protected", PREFIX, PROTECTED_CODE),
    ("marks", MARK, MARKS_CODE),
    ("topmarks", TOP_BOT_MARK, TOP_MARK_CODE + MARKS_CODE),
    ("firstmarks", TOP_BOT_MARK, FIRST_MARK_CODE + MARKS_CODE),
    ("botmarks", TOP_BOT_MARK, BOT_MARK_CODE + MARKS_CODE),
    (
        "splitfirstmarks",
        TOP_BOT_MARK,
        SPLIT_FIRST_MARK_CODE + MARKS_CODE,
    ),
    (
        "splitbotmarks",
        TOP_BOT_MARK,
        SPLIT_BOT_MARK_CODE + MARKS_CODE,
    ),
    ("pagediscards", UN_VBOX, PAGE_DISCARDS_CODE),
    ("splitdiscards", UN_VBOX, SPLIT_DISCARDS_CODE),
    ("beginL", VALIGN, BEGIN_L_CODE),
    ("endL", VALIGN, END_L_CODE),
    ("beginR", VALIGN, BEGIN_R_CODE),
    ("endR", VALIGN, END_R_CODE),
    // pdfTeX: integer parameters
    ("pdfoutput", ASSIGN_INT, INT_BASE + PDF_OUTPUT_CODE),
    (
        "pdfcompresslevel",
        ASSIGN_INT,
        INT_BASE + PDF_COMPRESS_LEVEL_CODE,
    ),
    (
        "pdfobjcompresslevel",
        ASSIGN_INT,
        INT_BASE + PDF_OBJCOMPRESSLEVEL_CODE,
    ),
    (
        "pdfdecimaldigits",
        ASSIGN_INT,
        INT_BASE + PDF_DECIMAL_DIGITS_CODE,
    ),
    ("pdfmovechars", ASSIGN_INT, INT_BASE + PDF_MOVE_CHARS_CODE),
    (
        "pdfimageresolution",
        ASSIGN_INT,
        INT_BASE + PDF_IMAGE_RESOLUTION_CODE,
    ),
    (
        "pdfpkresolution",
        ASSIGN_INT,
        INT_BASE + PDF_PK_RESOLUTION_CODE,
    ),
    (
        "pdfuniqueresname",
        ASSIGN_INT,
        INT_BASE + PDF_UNIQUE_RESNAME_CODE,
    ),
    (
        "pdfoptionpdfminorversion",
        ASSIGN_INT,
        INT_BASE + PDF_MINOR_VERSION_CODE,
    ),
    (
        "pdfoptionalwaysusepdfpagebox",
        ASSIGN_INT,
        INT_BASE + PDF_OPTION_ALWAYS_USE_PDFPAGEBOX_CODE,
    ),
    (
        "pdfoptionpdfinclusionerrorlevel",
        ASSIGN_INT,
        INT_BASE + PDF_OPTION_PDF_INCLUSION_ERRORLEVEL_CODE,
    ),
    (
        "pdfmajorversion",
        ASSIGN_INT,
        INT_BASE + PDF_MAJOR_VERSION_CODE,
    ),
    (
        "pdfminorversion",
        ASSIGN_INT,
        INT_BASE + PDF_MINOR_VERSION_CODE,
    ),
    (
        "pdfforcepagebox",
        ASSIGN_INT,
        INT_BASE + PDF_FORCE_PAGEBOX_CODE,
    ),
    ("pdfpagebox", ASSIGN_INT, INT_BASE + PDF_PAGEBOX_CODE),
    (
        "pdfinclusionerrorlevel",
        ASSIGN_INT,
        INT_BASE + PDF_INCLUSION_ERRORLEVEL_CODE,
    ),
    ("pdfgamma", ASSIGN_INT, INT_BASE + PDF_GAMMA_CODE),
    ("pdfimagegamma", ASSIGN_INT, INT_BASE + PDF_IMAGE_GAMMA_CODE),
    (
        "pdfimagehicolor",
        ASSIGN_INT,
        INT_BASE + PDF_IMAGE_HICOLOR_CODE,
    ),
    (
        "pdfimageapplygamma",
        ASSIGN_INT,
        INT_BASE + PDF_IMAGE_APPLY_GAMMA_CODE,
    ),
    (
        "pdfadjustspacing",
        ASSIGN_INT,
        INT_BASE + PDF_ADJUST_SPACING_CODE,
    ),
    (
        "pdfprotrudechars",
        ASSIGN_INT,
        INT_BASE + PDF_PROTRUDE_CHARS_CODE,
    ),
    (
        "pdftracingfonts",
        ASSIGN_INT,
        INT_BASE + PDF_TRACING_FONTS_CODE,
    ),
    (
        "pdfadjustinterwordglue",
        ASSIGN_INT,
        INT_BASE + PDF_ADJUST_INTERWORD_GLUE_CODE,
    ),
    (
        "pdfprependkern",
        ASSIGN_INT,
        INT_BASE + PDF_PREPEND_KERN_CODE,
    ),
    ("pdfappendkern", ASSIGN_INT, INT_BASE + PDF_APPEND_KERN_CODE),
    (
        "pdfgentounicode",
        ASSIGN_INT,
        INT_BASE + PDF_GEN_TOUNICODE_CODE,
    ),
    ("pdfdraftmode", ASSIGN_INT, INT_BASE + PDF_DRAFTMODE_CODE),
    (
        "pdfinclusioncopyfonts",
        ASSIGN_INT,
        INT_BASE + PDF_INCLUSION_COPY_FONTS_CODE,
    ),
    (
        "pdfsuppresswarningdupdest",
        ASSIGN_INT,
        INT_BASE + PDF_SUPPRESS_WARNING_DUP_DEST_CODE,
    ),
    (
        "pdfsuppresswarningdupmap",
        ASSIGN_INT,
        INT_BASE + PDF_SUPPRESS_WARNING_DUP_MAP_CODE,
    ),
    (
        "pdfsuppresswarningpagegroup",
        ASSIGN_INT,
        INT_BASE + PDF_SUPPRESS_WARNING_PAGE_GROUP_CODE,
    ),
    (
        "pdfinfoomitdate",
        ASSIGN_INT,
        INT_BASE + PDF_INFO_OMIT_DATE_CODE,
    ),
    (
        "pdfsuppressptexinfo",
        ASSIGN_INT,
        INT_BASE + PDF_SUPPRESS_PTEX_INFO_CODE,
    ),
    (
        "pdfomitcharset",
        ASSIGN_INT,
        INT_BASE + PDF_OMIT_CHARSET_CODE,
    ),
    (
        "pdfomitinfodict",
        ASSIGN_INT,
        INT_BASE + PDF_OMIT_INFO_DICT_CODE,
    ),
    (
        "pdfomitprocset",
        ASSIGN_INT,
        INT_BASE + PDF_OMIT_PROCSET_CODE,
    ),
    (
        "pdfptexuseunderscore",
        ASSIGN_INT,
        INT_BASE + PDF_PTEX_USE_UNDERSCORE_CODE,
    ),
    ("synctex", ASSIGN_INT, INT_BASE + SYNCTEX_CODE),
    ("partokenname", READ_TO_CS, PAR_TOKEN_NAME_CODE),
    ("showstream", ASSIGN_INT, INT_BASE + SHOW_STREAM_CODE),
    (
        "tracingstacklevels",
        ASSIGN_INT,
        INT_BASE + TRACING_STACK_LEVELS_CODE,
    ),
    (
        "partokencontext",
        ASSIGN_INT,
        INT_BASE + PARTOKEN_CONTEXT_CODE,
    ),
    // pdfTeX: dimension and token parameters
    ("pdfhorigin", ASSIGN_DIMEN, DIMEN_BASE + PDF_H_ORIGIN_CODE),
    ("pdfvorigin", ASSIGN_DIMEN, DIMEN_BASE + PDF_V_ORIGIN_CODE),
    (
        "pdfpagewidth",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_PAGE_WIDTH_CODE,
    ),
    (
        "pdfpageheight",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_PAGE_HEIGHT_CODE,
    ),
    (
        "pdflinkmargin",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_LINK_MARGIN_CODE,
    ),
    (
        "pdfdestmargin",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_DEST_MARGIN_CODE,
    ),
    (
        "pdfthreadmargin",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_THREAD_MARGIN_CODE,
    ),
    (
        "pdffirstlineheight",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_FIRST_LINE_HEIGHT_CODE,
    ),
    (
        "pdflastlinedepth",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_LAST_LINE_DEPTH_CODE,
    ),
    (
        "pdfeachlineheight",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_EACH_LINE_HEIGHT_CODE,
    ),
    (
        "pdfeachlinedepth",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_EACH_LINE_DEPTH_CODE,
    ),
    (
        "pdfignoreddimen",
        ASSIGN_DIMEN,
        DIMEN_BASE + PDF_IGNORED_DIMEN_CODE,
    ),
    ("pdfpxdimen", ASSIGN_DIMEN, DIMEN_BASE + PDF_PX_DIMEN_CODE),
    ("pdfpagesattr", ASSIGN_TOKS, PDF_PAGES_ATTR_LOC),
    ("pdfpageattr", ASSIGN_TOKS, PDF_PAGE_ATTR_LOC),
    ("pdfpageresources", ASSIGN_TOKS, PDF_PAGE_RESOURCES_LOC),
    ("pdfpkmode", ASSIGN_TOKS, PDF_PK_MODE_LOC),
    // pdfTeX: read-only quantities
    ("pdftexversion", LAST_ITEM, PDFTEX_VERSION_CODE),
    ("pdflastobj", LAST_ITEM, PDF_LAST_OBJ_CODE),
    ("pdflastxform", LAST_ITEM, PDF_LAST_XFORM_CODE),
    ("pdflastximage", LAST_ITEM, PDF_LAST_XIMAGE_CODE),
    ("pdflastximagepages", LAST_ITEM, PDF_LAST_XIMAGE_PAGES_CODE),
    (
        "pdflastximagecolordepth",
        LAST_ITEM,
        PDF_LAST_XIMAGE_COLORDEPTH_CODE,
    ),
    ("pdflastannot", LAST_ITEM, PDF_LAST_ANNOT_CODE),
    ("pdflastlink", LAST_ITEM, PDF_LAST_LINK_CODE),
    ("pdflastxpos", LAST_ITEM, PDF_LAST_X_POS_CODE),
    ("pdflastypos", LAST_ITEM, PDF_LAST_Y_POS_CODE),
    ("pdfretval", LAST_ITEM, PDF_RETVAL_CODE),
    ("pdfelapsedtime", LAST_ITEM, ELAPSED_TIME_CODE),
    ("pdfshellescape", LAST_ITEM, PDF_SHELL_ESCAPE_CODE),
    ("pdfrandomseed", LAST_ITEM, RANDOM_SEED_CODE),
    // pdfTeX: expandable commands
    ("pdftexrevision", CONVERT, PDFTEX_REVISION_CODE),
    ("pdftexbanner", CONVERT, PDFTEX_BANNER_CODE),
    ("pdffontname", CONVERT, PDF_FONT_NAME_CODE),
    ("pdffontobjnum", CONVERT, PDF_FONT_OBJNUM_CODE),
    ("pdffontsize", CONVERT, PDF_FONT_SIZE_CODE),
    ("pdfpageref", CONVERT, PDF_PAGE_REF_CODE),
    ("pdfxformname", CONVERT, PDF_XFORM_NAME_CODE),
    ("pdfescapestring", CONVERT, PDF_ESCAPE_STRING_CODE),
    ("pdfescapename", CONVERT, PDF_ESCAPE_NAME_CODE),
    ("pdfescapehex", CONVERT, PDF_ESCAPE_HEX_CODE),
    ("pdfunescapehex", CONVERT, PDF_UNESCAPE_HEX_CODE),
    ("leftmarginkern", CONVERT, LEFT_MARGIN_KERN_CODE),
    ("rightmarginkern", CONVERT, RIGHT_MARGIN_KERN_CODE),
    ("pdfstrcmp", CONVERT, PDF_STRCMP_CODE),
    ("pdfcolorstackinit", CONVERT, PDF_COLORSTACK_INIT_CODE),
    ("pdfcreationdate", CONVERT, PDF_CREATION_DATE_CODE),
    ("pdffilemoddate", CONVERT, PDF_FILE_MOD_DATE_CODE),
    ("pdffilesize", CONVERT, PDF_FILE_SIZE_CODE),
    ("pdfmdfivesum", CONVERT, PDF_MDFIVE_SUM_CODE),
    ("pdffiledump", CONVERT, PDF_FILE_DUMP_CODE),
    ("pdfmatch", CONVERT, PDF_MATCH_CODE),
    ("pdflastmatch", CONVERT, PDF_LAST_MATCH_CODE),
    ("pdfuniformdeviate", CONVERT, UNIFORM_DEVIATE_CODE),
    ("pdfnormaldeviate", CONVERT, NORMAL_DEVIATE_CODE),
    ("pdfinsertht", CONVERT, PDF_INSERT_HT_CODE),
    ("pdfximagebbox", CONVERT, PDF_XIMAGE_BBOX_CODE),
    ("expanded", CONVERT, EXPANDED_CODE),
    ("ifincsname", IF_TEST, IF_IN_CSNAME_CODE),
    ("ifpdfprimitive", IF_TEST, IF_PDF_PRIMITIVE_CODE),
    ("ifpdfabsnum", IF_TEST, IF_PDF_ABS_NUM_CODE),
    ("ifpdfabsdim", IF_TEST, IF_PDF_ABS_DIM_CODE),
    ("pdfprimitive", NO_EXPAND, PDF_PRIMITIVE_CODE),
    // pdfTeX: typesetting commands
    ("quitvmode", START_PAR, QUIT_VMODE_CODE),
    ("letterspacefont", DEF_FONT, LETTERSPACE_FONT_CODE),
    ("pdfcopyfont", DEF_FONT, COPY_FONT_CODE),
    ("lpcode", ASSIGN_FONT_INT, LP_CODE_BASE),
    ("rpcode", ASSIGN_FONT_INT, RP_CODE_BASE),
    ("efcode", ASSIGN_FONT_INT, EF_CODE_BASE),
    ("tagcode", ASSIGN_FONT_INT, TAG_CODE),
    ("knbscode", ASSIGN_FONT_INT, KN_BS_CODE_BASE),
    ("stbscode", ASSIGN_FONT_INT, ST_BS_CODE_BASE),
    ("shbscode", ASSIGN_FONT_INT, SH_BS_CODE_BASE),
    ("knbccode", ASSIGN_FONT_INT, KN_BC_CODE_BASE),
    ("knaccode", ASSIGN_FONT_INT, KN_AC_CODE_BASE),
    ("pdfnoligatures", ASSIGN_FONT_INT, NO_LIG_CODE),
    // pdfTeX: PDF objects and page contents
    ("pdfliteral", EXTENSION, PDF_LITERAL_NODE),
    ("pdfcolorstack", EXTENSION, PDF_COLORSTACK_NODE),
    ("pdfsetmatrix", EXTENSION, PDF_SETMATRIX_NODE),
    ("pdfsave", EXTENSION, PDF_SAVE_NODE),
    ("pdfrestore", EXTENSION, PDF_RESTORE_NODE),
    ("pdfobj", EXTENSION, PDF_OBJ_CODE),
    ("pdfrefobj", EXTENSION, PDF_REFOBJ_NODE),
    ("pdfxform", EXTENSION, PDF_XFORM_CODE),
    ("pdfrefxform", EXTENSION, PDF_REFXFORM_NODE),
    ("pdfximage", EXTENSION, PDF_XIMAGE_CODE),
    ("pdfrefximage", EXTENSION, PDF_REFXIMAGE_NODE),
    ("pdfannot", EXTENSION, PDF_ANNOT_NODE),
    ("pdfstartlink", EXTENSION, PDF_START_LINK_NODE),
    ("pdfendlink", EXTENSION, PDF_END_LINK_NODE),
    ("pdfrunninglinkoff", EXTENSION, PDF_RUNNING_LINK_OFF_NODE),
    ("pdfrunninglinkon", EXTENSION, PDF_RUNNING_LINK_ON_NODE),
    ("pdfoutline", EXTENSION, PDF_OUTLINE_CODE),
    ("pdfdest", EXTENSION, PDF_DEST_NODE),
    ("pdfthread", EXTENSION, PDF_THREAD_NODE),
    ("pdfstartthread", EXTENSION, PDF_START_THREAD_NODE),
    ("pdfendthread", EXTENSION, PDF_END_THREAD_NODE),
    ("pdfsavepos", EXTENSION, PDF_SAVE_POS_NODE),
    ("pdfsnaprefpoint", EXTENSION, PDF_SNAP_REF_POINT_NODE),
    ("pdfsnapy", EXTENSION, PDF_SNAP_Y_NODE),
    ("pdfsnapycomp", EXTENSION, PDF_SNAP_Y_COMP_NODE),
    ("pdfinfo", EXTENSION, PDF_INFO_CODE),
    ("pdfcatalog", EXTENSION, PDF_CATALOG_CODE),
    ("pdfnames", EXTENSION, PDF_NAMES_CODE),
    ("pdffontattr", EXTENSION, PDF_FONT_ATTR_CODE),
    ("pdfincludechars", EXTENSION, PDF_INCLUDE_CHARS_CODE),
    ("pdfmapfile", EXTENSION, PDF_MAP_FILE_CODE),
    ("pdfmapline", EXTENSION, PDF_MAP_LINE_CODE),
    ("pdftrailer", EXTENSION, PDF_TRAILER_CODE),
    ("pdftrailerid", EXTENSION, PDF_TRAILER_ID_CODE),
    ("pdfresettimer", EXTENSION, RESET_TIMER_CODE),
    ("pdffontexpand", EXTENSION, PDF_FONT_EXPAND_CODE),
    ("pdfsetrandomseed", EXTENSION, SET_RANDOM_SEED_CODE),
    ("pdfglyphtounicode", EXTENSION, PDF_GLYPH_TO_UNICODE_CODE),
    (
        "pdfnobuiltintounicode",
        EXTENSION,
        PDF_NOBUILTIN_TOUNICODE_CODE,
    ),
    (
        "pdfinterwordspaceon",
        EXTENSION,
        PDF_INTERWORD_SPACE_ON_NODE,
    ),
    (
        "pdfinterwordspaceoff",
        EXTENSION,
        PDF_INTERWORD_SPACE_OFF_NODE,
    ),
    ("pdffakespace", EXTENSION, PDF_FAKE_SPACE_NODE),
    ("pdfspacefont", EXTENSION, PDF_SPACE_FONT_CODE),
];

/// One lookup table per compiled engine profile.
pub(crate) const PROGRAM_COUNT: usize = 2 + cfg!(feature = "luatex") as usize;

/// The name of an extension with these codes.
pub fn extended_name(program: Program, cmd: i32, chr: i32) -> Option<&'static str> {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    type Names = OnceLock<HashMap<(i32, i32), &'static str>>;
    static NAMES: [Names; PROGRAM_COUNT] = [const { OnceLock::new() }; PROGRAM_COUNT];
    let names = NAMES[program as usize].get_or_init(|| {
        extended_primitives(program)
            .iter()
            .map(|&(name, cmd, chr)| ((cmd, chr), name))
            .collect()
    });
    names.get(&(cmd, chr)).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique() {
        let mut names: Vec<_> = EXT_PRIMITIVES.iter().map(|p| p.0).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), EXT_PRIMITIVES.len());
    }

    #[test]
    fn modifiers_are_unique_except_for_documented_aliases() {
        let mut seen = std::collections::BTreeMap::new();
        for (name, cmd, chr) in EXT_PRIMITIVES {
            if let Some(other) = seen.insert((*cmd, *chr), *name) {
                assert_eq!(
                    (other, *name),
                    ("pdfoptionpdfminorversion", "pdfminorversion")
                );
            }
        }
    }
}
