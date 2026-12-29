//! The primitives of TeX: their names and codes, and the symbolic printing of
//! commands (sections 226, 265, 298 and all their continuations).

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::constants::*;
use crate::eqtb::{DIMEN_PAR_NAMES, GLUE_PAR_NAMES, INT_PAR_NAMES};
use crate::extcodes::*;
use crate::state::*;
use crate::xetexcodes::extended_primitives;

/// Name, command code and operand of the primitives that are not parameters.
/// "Put each of TeX's primitives into the hash table", by section.
const PRIMITIVES: [(&str, i32, i32); 222] = [
    // 265
    (" ", EX_SPACE, 0),
    ("/", ITAL_CORR, 0),
    ("accent", ACCENT, 0),
    ("advance", ADVANCE, 0),
    ("afterassignment", AFTER_ASSIGNMENT, 0),
    ("aftergroup", AFTER_GROUP, 0),
    ("begingroup", BEGIN_GROUP, 0),
    ("char", CHAR_NUM, 0),
    ("csname", CS_NAME, 0),
    ("delimiter", DELIM_NUM, 0),
    ("divide", DIVIDE, 0),
    ("endcsname", END_CS_NAME, 0),
    ("endgroup", END_GROUP, 0),
    ("expandafter", EXPAND_AFTER, 0),
    ("font", DEF_FONT, 0),
    ("fontdimen", ASSIGN_FONT_DIMEN, 0),
    ("halign", HALIGN, 0),
    ("hrule", HRULE, 0),
    ("ignorespaces", IGNORE_SPACES, 0),
    ("insert", INSERT, 0),
    ("mark", MARK, 0),
    ("mathaccent", MATH_ACCENT, 0),
    ("mathchar", MATH_CHAR_NUM, 0),
    ("mathchoice", MATH_CHOICE, 0),
    ("multiply", MULTIPLY, 0),
    ("noalign", NO_ALIGN, 0),
    ("noboundary", NO_BOUNDARY, 0),
    ("noexpand", NO_EXPAND, 0),
    ("nonscript", NON_SCRIPT, 0),
    ("omit", OMIT, 0),
    ("parshape", SET_SHAPE, PAR_SHAPE_LOC),
    ("penalty", BREAK_PENALTY, 0),
    ("prevgraf", SET_PREV_GRAF, 0),
    ("radical", RADICAL, 0),
    ("read", READ_TO_CS, 0),
    ("relax", RELAX, NO_CHAR),
    ("setbox", SET_BOX, 0),
    ("the", THE, 0),
    ("toks", TOKS_REGISTER, 0),
    ("vadjust", VADJUST, 0),
    ("valign", VALIGN, 0),
    ("vcenter", VCENTER, 0),
    ("vrule", VRULE, 0),
    // 334
    ("par", PAR_END, NO_CHAR),
    // 376
    ("input", INPUT, 0),
    ("endinput", INPUT, 1),
    // 384
    ("topmark", TOP_BOT_MARK, TOP_MARK_CODE),
    ("firstmark", TOP_BOT_MARK, FIRST_MARK_CODE),
    ("botmark", TOP_BOT_MARK, BOT_MARK_CODE),
    ("splitfirstmark", TOP_BOT_MARK, SPLIT_FIRST_MARK_CODE),
    ("splitbotmark", TOP_BOT_MARK, SPLIT_BOT_MARK_CODE),
    // 411
    ("count", REGISTER, INT_VAL),
    ("dimen", REGISTER, DIMEN_VAL),
    ("skip", REGISTER, GLUE_VAL),
    ("muskip", REGISTER, MU_VAL),
    // 416
    ("spacefactor", SET_AUX, HMODE),
    ("prevdepth", SET_AUX, VMODE),
    ("deadcycles", SET_PAGE_INT, 0),
    ("insertpenalties", SET_PAGE_INT, 1),
    ("wd", SET_BOX_DIMEN, WIDTH_OFFSET),
    ("ht", SET_BOX_DIMEN, HEIGHT_OFFSET),
    ("dp", SET_BOX_DIMEN, DEPTH_OFFSET),
    ("lastpenalty", LAST_ITEM, INT_VAL),
    ("lastkern", LAST_ITEM, DIMEN_VAL),
    ("lastskip", LAST_ITEM, GLUE_VAL),
    ("inputlineno", LAST_ITEM, INPUT_LINE_NO_CODE),
    ("badness", LAST_ITEM, BADNESS_CODE),
    // 468
    ("number", CONVERT, NUMBER_CODE),
    ("romannumeral", CONVERT, ROMAN_NUMERAL_CODE),
    ("string", CONVERT, STRING_CODE),
    ("meaning", CONVERT, MEANING_CODE),
    ("fontname", CONVERT, FONT_NAME_CODE),
    ("jobname", CONVERT, JOB_NAME_CODE),
    // 487
    ("if", IF_TEST, IF_CHAR_CODE),
    ("ifcat", IF_TEST, IF_CAT_CODE),
    ("ifnum", IF_TEST, IF_INT_CODE),
    ("ifdim", IF_TEST, IF_DIM_CODE),
    ("ifodd", IF_TEST, IF_ODD_CODE),
    ("ifvmode", IF_TEST, IF_VMODE_CODE),
    ("ifhmode", IF_TEST, IF_HMODE_CODE),
    ("ifmmode", IF_TEST, IF_MMODE_CODE),
    ("ifinner", IF_TEST, IF_INNER_CODE),
    ("ifvoid", IF_TEST, IF_VOID_CODE),
    ("ifhbox", IF_TEST, IF_HBOX_CODE),
    ("ifvbox", IF_TEST, IF_VBOX_CODE),
    ("ifx", IF_TEST, IFX_CODE),
    ("ifeof", IF_TEST, IF_EOF_CODE),
    ("iftrue", IF_TEST, IF_TRUE_CODE),
    ("iffalse", IF_TEST, IF_FALSE_CODE),
    ("ifcase", IF_TEST, IF_CASE_CODE),
    // 491
    ("fi", FI_OR_ELSE, FI_CODE),
    ("or", FI_OR_ELSE, OR_CODE),
    ("else", FI_OR_ELSE, ELSE_CODE),
    // 553
    ("nullfont", SET_FONT, NULL_FONT),
    // 780
    ("span", TAB_MARK, SPAN_CODE),
    ("cr", CAR_RET, CR_CODE),
    ("crcr", CAR_RET, CR_CR_CODE),
    // 983
    ("pagegoal", SET_PAGE_DIMEN, 0),
    ("pagetotal", SET_PAGE_DIMEN, 1),
    ("pagestretch", SET_PAGE_DIMEN, 2),
    ("pagefilstretch", SET_PAGE_DIMEN, 3),
    ("pagefillstretch", SET_PAGE_DIMEN, 4),
    ("pagefilllstretch", SET_PAGE_DIMEN, 5),
    ("pageshrink", SET_PAGE_DIMEN, 6),
    ("pagedepth", SET_PAGE_DIMEN, 7),
    // 1052
    ("end", STOP, 0),
    ("dump", STOP, 1),
    // 1058
    ("hskip", HSKIP, SKIP_CODE),
    ("hfil", HSKIP, FIL_CODE),
    ("hfill", HSKIP, FILL_CODE),
    ("hss", HSKIP, SS_CODE),
    ("hfilneg", HSKIP, FIL_NEG_CODE),
    ("vskip", VSKIP, SKIP_CODE),
    ("vfil", VSKIP, FIL_CODE),
    ("vfill", VSKIP, FILL_CODE),
    ("vss", VSKIP, SS_CODE),
    ("vfilneg", VSKIP, FIL_NEG_CODE),
    ("mskip", MSKIP, MSKIP_CODE),
    ("kern", KERN, EXPLICIT),
    ("mkern", MKERN, MU_GLUE),
    // 1071
    ("moveleft", HMOVE, 1),
    ("moveright", HMOVE, 0),
    ("raise", VMOVE, 1),
    ("lower", VMOVE, 0),
    ("box", MAKE_BOX, BOX_CODE),
    ("copy", MAKE_BOX, COPY_CODE),
    ("lastbox", MAKE_BOX, LAST_BOX_CODE),
    ("vsplit", MAKE_BOX, VSPLIT_CODE),
    ("vtop", MAKE_BOX, VTOP_CODE),
    ("vbox", MAKE_BOX, VTOP_CODE + VMODE),
    ("hbox", MAKE_BOX, VTOP_CODE + HMODE),
    ("shipout", LEADER_SHIP, A_LEADERS - 1),
    ("leaders", LEADER_SHIP, A_LEADERS),
    ("cleaders", LEADER_SHIP, C_LEADERS),
    ("xleaders", LEADER_SHIP, X_LEADERS),
    // 1088
    ("indent", START_PAR, 1),
    ("noindent", START_PAR, 0),
    // 1107
    ("unpenalty", REMOVE_ITEM, PENALTY_NODE),
    ("unkern", REMOVE_ITEM, KERN_NODE),
    ("unskip", REMOVE_ITEM, GLUE_NODE),
    ("unhbox", UN_HBOX, BOX_CODE),
    ("unhcopy", UN_HBOX, COPY_CODE),
    ("unvbox", UN_VBOX, BOX_CODE),
    ("unvcopy", UN_VBOX, COPY_CODE),
    // 1114
    ("-", DISCRETIONARY, 1),
    ("discretionary", DISCRETIONARY, 0),
    // 1141
    ("eqno", EQ_NO, 0),
    ("leqno", EQ_NO, 1),
    // 1156
    ("mathord", MATH_COMP, ORD_NOAD),
    ("mathop", MATH_COMP, OP_NOAD),
    ("mathbin", MATH_COMP, BIN_NOAD),
    ("mathrel", MATH_COMP, REL_NOAD),
    ("mathopen", MATH_COMP, OPEN_NOAD),
    ("mathclose", MATH_COMP, CLOSE_NOAD),
    ("mathpunct", MATH_COMP, PUNCT_NOAD),
    ("mathinner", MATH_COMP, INNER_NOAD),
    ("underline", MATH_COMP, UNDER_NOAD),
    ("overline", MATH_COMP, OVER_NOAD),
    ("displaylimits", LIMIT_SWITCH, NORMAL),
    ("limits", LIMIT_SWITCH, LIMITS),
    ("nolimits", LIMIT_SWITCH, NO_LIMITS),
    // 1169
    ("displaystyle", MATH_STYLE, DISPLAY_STYLE),
    ("textstyle", MATH_STYLE, TEXT_STYLE),
    ("scriptstyle", MATH_STYLE, SCRIPT_STYLE),
    ("scriptscriptstyle", MATH_STYLE, SCRIPT_SCRIPT_STYLE),
    // 1178
    ("above", ABOVE, ABOVE_CODE),
    ("over", ABOVE, OVER_CODE),
    ("atop", ABOVE, ATOP_CODE),
    ("abovewithdelims", ABOVE, DELIMITED_CODE + ABOVE_CODE),
    ("overwithdelims", ABOVE, DELIMITED_CODE + OVER_CODE),
    ("atopwithdelims", ABOVE, DELIMITED_CODE + ATOP_CODE),
    // 1188
    ("left", LEFT_RIGHT, LEFT_NOAD),
    ("right", LEFT_RIGHT, RIGHT_NOAD),
    // 1208
    ("long", PREFIX, 1),
    ("outer", PREFIX, 2),
    ("global", PREFIX, 4),
    ("def", DEF, 0),
    ("gdef", DEF, 1),
    ("edef", DEF, 2),
    ("xdef", DEF, 3),
    // 1219
    ("let", LET, NORMAL),
    ("futurelet", LET, NORMAL + 1),
    // 1222
    ("chardef", SHORTHAND_DEF, CHAR_DEF_CODE),
    ("mathchardef", SHORTHAND_DEF, MATH_CHAR_DEF_CODE),
    ("countdef", SHORTHAND_DEF, COUNT_DEF_CODE),
    ("dimendef", SHORTHAND_DEF, DIMEN_DEF_CODE),
    ("skipdef", SHORTHAND_DEF, SKIP_DEF_CODE),
    ("muskipdef", SHORTHAND_DEF, MU_SKIP_DEF_CODE),
    ("toksdef", SHORTHAND_DEF, TOKS_DEF_CODE),
    // 1230
    ("catcode", DEF_CODE, CAT_CODE_BASE),
    ("mathcode", DEF_CODE, MATH_CODE_BASE),
    ("lccode", DEF_CODE, LC_CODE_BASE),
    ("uccode", DEF_CODE, UC_CODE_BASE),
    ("sfcode", DEF_CODE, SF_CODE_BASE),
    ("delcode", DEF_CODE, DEL_CODE_BASE),
    ("textfont", DEF_FAMILY, MATH_FONT_BASE),
    ("scriptfont", DEF_FAMILY, MATH_FONT_BASE + SCRIPT_SIZE),
    (
        "scriptscriptfont",
        DEF_FAMILY,
        MATH_FONT_BASE + SCRIPT_SCRIPT_SIZE,
    ),
    // 1250
    ("hyphenation", HYPH_DATA, 0),
    ("patterns", HYPH_DATA, 1),
    // 1254
    ("hyphenchar", ASSIGN_FONT_INT, 0),
    ("skewchar", ASSIGN_FONT_INT, 1),
    // 1262
    ("batchmode", SET_INTERACTION, BATCH_MODE),
    ("nonstopmode", SET_INTERACTION, NONSTOP_MODE),
    ("scrollmode", SET_INTERACTION, SCROLL_MODE),
    ("errorstopmode", SET_INTERACTION, ERROR_STOP_MODE),
    // 1272
    ("openin", IN_STREAM, 1),
    ("closein", IN_STREAM, 0),
    // 1277
    ("message", MESSAGE, 0),
    ("errmessage", MESSAGE, 1),
    // 1286
    ("lowercase", CASE_SHIFT, LC_CODE_BASE),
    ("uppercase", CASE_SHIFT, UC_CODE_BASE),
    // 1291
    ("show", XRAY, SHOW_CODE),
    ("showbox", XRAY, SHOW_BOX_CODE),
    ("showthe", XRAY, SHOW_THE_CODE),
    ("showlists", XRAY, SHOW_LISTS_CODE),
    // 1344
    ("openout", EXTENSION, OPEN_NODE),
    ("write", EXTENSION, WRITE_NODE),
    ("closeout", EXTENSION, CLOSE_NODE),
    ("special", EXTENSION, SPECIAL_NODE),
    ("immediate", EXTENSION, IMMEDIATE_CODE),
    ("setlanguage", EXTENSION, SET_LANGUAGE_CODE),
];

/// 230: the token list parameters.
const TOKEN_PARAMETERS: [(&str, i32); 9] = [
    ("output", OUTPUT_ROUTINE_LOC),
    ("everypar", EVERY_PAR_LOC),
    ("everymath", EVERY_MATH_LOC),
    ("everydisplay", EVERY_DISPLAY_LOC),
    ("everyhbox", EVERY_HBOX_LOC),
    ("everyvbox", EVERY_VBOX_LOC),
    ("everyjob", EVERY_JOB_LOC),
    ("everycr", EVERY_CR_LOC),
    ("errhelp", ERR_HELP_LOC),
];

/// A number that changes when a primitive or its codes change. Format files contain
/// it, because they are useless to an engine with other codes.
pub(crate) fn primitives_fingerprint(program: Program) -> u64 {
    let parameters = GLUE_PAR_NAMES
        .iter()
        .chain(&INT_PAR_NAMES)
        .chain(&DIMEN_PAR_NAMES)
        .map(|&name| (name, 0, 0));
    let tokens = TOKEN_PARAMETERS.iter().map(|&(name, loc)| (name, 0, loc));
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    let mut add = |c: u32| h = (h ^ u64::from(c)).wrapping_mul(0x0100_0000_01B3);
    let extensions = extended_primitives(program).iter().copied();
    let all = PRIMITIVES
        .into_iter()
        .chain(parameters)
        .chain(tokens)
        .chain(extensions);
    for (name, command, operand) in all {
        name.bytes().for_each(|c| add(u32::from(c)));
        add(command as u32);
        add(operand as u32);
    }
    h
}

/// The part of `print_cmd_chr` that prints one `print_esc("...")`. `None` for
/// commands that need more than that.
fn escaped_name(cmd: i32, chr_code: i32) -> Option<&'static str> {
    let name = match cmd {
        // 266
        ACCENT => "accent",
        ADVANCE => "advance",
        AFTER_ASSIGNMENT => "afterassignment",
        AFTER_GROUP => "aftergroup",
        ASSIGN_FONT_DIMEN => "fontdimen",
        BEGIN_GROUP => "begingroup",
        BREAK_PENALTY => "penalty",
        CHAR_NUM => "char",
        CS_NAME => "csname",
        DEF_FONT => "font",
        DELIM_NUM => "delimiter",
        DIVIDE => "divide",
        END_CS_NAME => "endcsname",
        END_GROUP => "endgroup",
        EX_SPACE => " ",
        EXPAND_AFTER => "expandafter",
        HALIGN => "halign",
        HRULE => "hrule",
        IGNORE_SPACES => match chr_code {
            0 => "ignorespaces",
            _ => "pdfprimitive",
        },
        INSERT => "insert",
        ITAL_CORR => "/",
        MARK => "mark",
        MATH_ACCENT => "mathaccent",
        MATH_CHAR_NUM => "mathchar",
        MATH_CHOICE => "mathchoice",
        MULTIPLY => "multiply",
        NO_ALIGN => "noalign",
        NO_BOUNDARY => "noboundary",
        NO_EXPAND => "noexpand",
        NON_SCRIPT => "nonscript",
        OMIT => "omit",
        RADICAL => "radical",
        READ_TO_CS => "read",
        RELAX => "relax",
        SET_BOX => "setbox",
        SET_PREV_GRAF => "prevgraf",
        SET_SHAPE => "parshape",
        THE => "the",
        TOKS_REGISTER => "toks",
        VADJUST => "vadjust",
        VALIGN => "valign",
        VCENTER => "vcenter",
        VRULE => "vrule",
        // 335
        PAR_END => "par",
        // 377
        INPUT => match chr_code {
            0 => "input",
            _ => "endinput",
        },
        // 385
        TOP_BOT_MARK => match chr_code {
            FIRST_MARK_CODE => "firstmark",
            BOT_MARK_CODE => "botmark",
            SPLIT_FIRST_MARK_CODE => "splitfirstmark",
            SPLIT_BOT_MARK_CODE => "splitbotmark",
            _ => "topmark",
        },
        // 412
        REGISTER => match chr_code {
            INT_VAL => "count",
            DIMEN_VAL => "dimen",
            GLUE_VAL => "skip",
            _ => "muskip",
        },
        // 417
        SET_AUX => match chr_code {
            VMODE => "prevdepth",
            _ => "spacefactor",
        },
        SET_PAGE_INT => match chr_code {
            0 => "deadcycles",
            _ => "insertpenalties",
        },
        SET_BOX_DIMEN => match chr_code {
            WIDTH_OFFSET => "wd",
            HEIGHT_OFFSET => "ht",
            _ => "dp",
        },
        LAST_ITEM => match chr_code {
            INT_VAL => "lastpenalty",
            DIMEN_VAL => "lastkern",
            GLUE_VAL => "lastskip",
            INPUT_LINE_NO_CODE => "inputlineno",
            _ => "badness",
        },
        // 469
        CONVERT => match chr_code {
            NUMBER_CODE => "number",
            ROMAN_NUMERAL_CODE => "romannumeral",
            STRING_CODE => "string",
            MEANING_CODE => "meaning",
            FONT_NAME_CODE => "fontname",
            _ => "jobname",
        },
        // 488
        IF_TEST => match chr_code {
            IF_CAT_CODE => "ifcat",
            IF_INT_CODE => "ifnum",
            IF_DIM_CODE => "ifdim",
            IF_ODD_CODE => "ifodd",
            IF_VMODE_CODE => "ifvmode",
            IF_HMODE_CODE => "ifhmode",
            IF_MMODE_CODE => "ifmmode",
            IF_INNER_CODE => "ifinner",
            IF_VOID_CODE => "ifvoid",
            IF_HBOX_CODE => "ifhbox",
            IF_VBOX_CODE => "ifvbox",
            IFX_CODE => "ifx",
            IF_EOF_CODE => "ifeof",
            IF_TRUE_CODE => "iftrue",
            IF_FALSE_CODE => "iffalse",
            IF_CASE_CODE => "ifcase",
            _ => "if",
        },
        // 492
        FI_OR_ELSE => match chr_code {
            FI_CODE => "fi",
            OR_CODE => "or",
            _ => "else",
        },
        // 781
        TAB_MARK if chr_code == SPAN_CODE => "span",
        CAR_RET => match chr_code {
            CR_CODE => "cr",
            _ => "crcr",
        },
        // 984
        SET_PAGE_DIMEN => match chr_code {
            0 => "pagegoal",
            1 => "pagetotal",
            2 => "pagestretch",
            3 => "pagefilstretch",
            4 => "pagefillstretch",
            5 => "pagefilllstretch",
            6 => "pageshrink",
            _ => "pagedepth",
        },
        // 1053
        STOP => match chr_code {
            1 => "dump",
            _ => "end",
        },
        // 1059
        HSKIP => match chr_code {
            SKIP_CODE => "hskip",
            FIL_CODE => "hfil",
            FILL_CODE => "hfill",
            SS_CODE => "hss",
            _ => "hfilneg",
        },
        VSKIP => match chr_code {
            SKIP_CODE => "vskip",
            FIL_CODE => "vfil",
            FILL_CODE => "vfill",
            SS_CODE => "vss",
            _ => "vfilneg",
        },
        MSKIP => "mskip",
        KERN => "kern",
        MKERN => "mkern",
        // 1072
        HMOVE => match chr_code {
            1 => "moveleft",
            _ => "moveright",
        },
        VMOVE => match chr_code {
            1 => "raise",
            _ => "lower",
        },
        MAKE_BOX => match chr_code {
            BOX_CODE => "box",
            COPY_CODE => "copy",
            LAST_BOX_CODE => "lastbox",
            VSPLIT_CODE => "vsplit",
            VTOP_CODE => "vtop",
            _ if chr_code == VTOP_CODE + VMODE => "vbox",
            _ => "hbox",
        },
        LEADER_SHIP => match chr_code {
            A_LEADERS => "leaders",
            C_LEADERS => "cleaders",
            X_LEADERS => "xleaders",
            _ => "shipout",
        },
        // 1089
        START_PAR => match chr_code {
            0 => "noindent",
            _ => "indent",
        },
        // 1108
        REMOVE_ITEM => match chr_code {
            GLUE_NODE => "unskip",
            KERN_NODE => "unkern",
            _ => "unpenalty",
        },
        UN_HBOX => match chr_code {
            COPY_CODE => "unhcopy",
            _ => "unhbox",
        },
        UN_VBOX => match chr_code {
            COPY_CODE => "unvcopy",
            _ => "unvbox",
        },
        // 1115
        DISCRETIONARY => match chr_code {
            1 => "-",
            _ => "discretionary",
        },
        // 1143
        EQ_NO => match chr_code {
            1 => "leqno",
            _ => "eqno",
        },
        // 1157
        MATH_COMP => match chr_code {
            ORD_NOAD => "mathord",
            OP_NOAD => "mathop",
            BIN_NOAD => "mathbin",
            REL_NOAD => "mathrel",
            OPEN_NOAD => "mathopen",
            CLOSE_NOAD => "mathclose",
            PUNCT_NOAD => "mathpunct",
            INNER_NOAD => "mathinner",
            UNDER_NOAD => "underline",
            _ => "overline",
        },
        LIMIT_SWITCH => match chr_code {
            LIMITS => "limits",
            NO_LIMITS => "nolimits",
            _ => "displaylimits",
        },
        // 1179
        ABOVE => match chr_code {
            OVER_CODE => "over",
            ATOP_CODE => "atop",
            _ if chr_code == DELIMITED_CODE + ABOVE_CODE => "abovewithdelims",
            _ if chr_code == DELIMITED_CODE + OVER_CODE => "overwithdelims",
            _ if chr_code == DELIMITED_CODE + ATOP_CODE => "atopwithdelims",
            _ => "above",
        },
        // 1189
        LEFT_RIGHT => match chr_code {
            LEFT_NOAD => "left",
            _ => "right",
        },
        // 1209
        PREFIX => match chr_code {
            1 => "long",
            2 => "outer",
            _ => "global",
        },
        DEF => match chr_code {
            0 => "def",
            1 => "gdef",
            2 => "edef",
            _ => "xdef",
        },
        // 1220
        LET => match chr_code {
            NORMAL => "let",
            _ => "futurelet",
        },
        // 1223
        SHORTHAND_DEF => match chr_code {
            CHAR_DEF_CODE => "chardef",
            MATH_CHAR_DEF_CODE => "mathchardef",
            COUNT_DEF_CODE => "countdef",
            DIMEN_DEF_CODE => "dimendef",
            SKIP_DEF_CODE => "skipdef",
            MU_SKIP_DEF_CODE => "muskipdef",
            _ => "toksdef",
        },
        // 1231
        DEF_CODE => match chr_code {
            CAT_CODE_BASE => "catcode",
            MATH_CODE_BASE => "mathcode",
            LC_CODE_BASE => "lccode",
            UC_CODE_BASE => "uccode",
            SF_CODE_BASE => "sfcode",
            _ => "delcode",
        },
        // 1251
        HYPH_DATA => match chr_code {
            1 => "patterns",
            _ => "hyphenation",
        },
        // 1255
        ASSIGN_FONT_INT => match chr_code {
            0 => "hyphenchar",
            _ => "skewchar",
        },
        // 1263
        SET_INTERACTION => match chr_code {
            BATCH_MODE => "batchmode",
            NONSTOP_MODE => "nonstopmode",
            SCROLL_MODE => "scrollmode",
            _ => "errorstopmode",
        },
        // 1273
        IN_STREAM => match chr_code {
            0 => "closein",
            _ => "openin",
        },
        // 1278
        MESSAGE => match chr_code {
            0 => "message",
            _ => "errmessage",
        },
        // 1287
        CASE_SHIFT => match chr_code {
            LC_CODE_BASE => "lowercase",
            _ => "uppercase",
        },
        // 1292
        XRAY => match chr_code {
            SHOW_BOX_CODE => "showbox",
            SHOW_THE_CODE => "showthe",
            SHOW_LISTS_CODE => "showlists",
            _ => "show",
        },
        // 1295
        LONG_CALL => "long macro",
        OUTER_CALL => "outer macro",
        END_TEMPLATE => "outer endtemplate",
        // 1346
        EXTENSION => match chr_code {
            OPEN_NODE => "openout",
            WRITE_NODE => "write",
            CLOSE_NODE => "closeout",
            SPECIAL_NODE => "special",
            IMMEDIATE_CODE => "immediate",
            SET_LANGUAGE_CODE => "setlanguage",
            _ => return None,
        },
        _ => return None,
    };
    Some(name)
}

/// The commands of section 298 that show a character.
fn character_description(cmd: i32) -> Option<&'static str> {
    Some(match cmd {
        LEFT_BRACE => "begin-group character ",
        RIGHT_BRACE => "end-group character ",
        MATH_SHIFT => "math shift character ",
        MAC_PARAM => "macro parameter character ",
        SUP_MARK => "superscript character ",
        SUB_MARK => "subscript character ",
        SPACER => "blank space ",
        LETTER => "the letter ",
        OTHER_CHAR => "the character ",
        // 781
        TAB_MARK => "alignment tab character ",
        _ => return None,
    })
}

/// 226, 230, 238, 248: the parameters as primitives.
fn parameters() -> impl Iterator<Item = Primitive> {
    let glue = (0..).zip(GLUE_PAR_NAMES).map(|(code, name)| {
        let command = if code < THIN_MU_SKIP_CODE {
            ASSIGN_GLUE
        } else {
            ASSIGN_MU_GLUE
        };
        (name, command, GLUE_BASE + code)
    });
    let toks = TOKEN_PARAMETERS
        .into_iter()
        .map(|(name, loc)| (name, ASSIGN_TOKS, loc));
    let int = (0..)
        .zip(INT_PAR_NAMES)
        .map(|(code, name)| (name, ASSIGN_INT, INT_BASE + code));
    let dimen = (0..)
        .zip(DIMEN_PAR_NAMES)
        .map(|(code, name)| (name, ASSIGN_DIMEN, DIMEN_BASE + code));
    glue.chain(toks).chain(int).chain(dimen)
}

/// Command code and operand of every primitive by name, for `\pdfprimitive`.
type Meanings = HashMap<&'static [u8], (i32, i32)>;

pub(crate) fn meanings(program: Program) -> &'static Meanings {
    static MEANINGS: [OnceLock<Meanings>; crate::extcodes::PROGRAM_COUNT] =
        [const { OnceLock::new() }; crate::extcodes::PROGRAM_COUNT];
    MEANINGS[program as usize].get_or_init(|| {
        parameters()
            .chain(PRIMITIVES)
            .chain(extended_primitives(program).iter().copied())
            .map(|(name, command, operand)| (name.as_bytes(), (command, operand)))
            .collect()
    })
}

impl Engine {
    /// What the name of the control sequence `cs` means as a primitive, whatever
    /// its current definition is.
    pub(crate) fn primitive_meaning(&self, cs: Ptr) -> Option<(i32, i32)> {
        let meanings = meanings(self.config.program);
        if (SINGLE_BASE..NULL_CS).contains(&cs) {
            return meanings.get(&[(cs - SINGLE_BASE) as u8][..]).copied();
        }
        (HASH_BASE..UNDEFINED_CONTROL_SEQUENCE)
            .contains(&cs)
            .then(|| meanings.get(self.str_bytes(self.cs_text(cs))).copied())
            .flatten()
    }

    /// 298
    pub fn print_cmd_chr(&mut self, cmd: i32, chr_code: i32) {
        #[cfg(feature = "luatex")]
        if matches!(cmd, CONVERT | EXTENSION) && chr_code >= crate::luatex::SLOT_BASE {
            if cmd == CONVERT {
                self.print_s("expandable ");
            }
            self.print_s("luacall ");
            self.print_int(chr_code - crate::luatex::SLOT_BASE);
            return;
        }
        let mut chr_code = chr_code;
        if cmd == IF_TEST && chr_code >= UNLESS_CODE {
            self.print_esc("unless");
            chr_code -= UNLESS_CODE;
        } else if self.is_protected_macro(cmd, chr_code) {
            self.print_esc("protected");
            if cmd == CALL {
                self.print_char(i32::from(b' '));
            }
        }
        if let Some(name) = extended_name(self.config.program, cmd, chr_code) {
            self.print_esc(name);
            return;
        }
        if let Some(name) = escaped_name(cmd, chr_code) {
            self.print_esc(name);
            return;
        }
        if let Some(description) = character_description(cmd) {
            self.print_s(description);
            self.print_character(chr_code);
            return;
        }
        match cmd {
            ENDV => self.print_s("end of alignment template"),
            // 227
            ASSIGN_GLUE | ASSIGN_MU_GLUE => {
                if chr_code < SKIP_BASE {
                    self.print_skip_param(chr_code - GLUE_BASE);
                } else if chr_code < MU_SKIP_BASE {
                    self.print_esc("skip");
                    self.print_int(chr_code - SKIP_BASE);
                } else {
                    self.print_esc("muskip");
                    self.print_int(chr_code - MU_SKIP_BASE);
                }
            }
            // 231
            ASSIGN_TOKS => {
                if chr_code >= TOKS_BASE {
                    self.print_esc("toks");
                    self.print_int(chr_code - TOKS_BASE);
                } else {
                    let parameter = TOKEN_PARAMETERS.iter().find(|&&(_, loc)| loc == chr_code);
                    self.print_esc(parameter.map_or("errhelp", |&(name, _)| name));
                }
            }
            #[cfg(feature = "luatex")]
            ASSIGN_INT if chr_code >= crate::luatex::attributes::BASE => {
                self.print_esc("attribute");
                self.print_int(chr_code - crate::luatex::attributes::BASE);
            }
            // 239
            ASSIGN_INT => {
                if chr_code < COUNT_BASE {
                    self.print_param(chr_code - INT_BASE);
                } else {
                    self.print_esc("count");
                    self.print_int(chr_code - COUNT_BASE);
                }
            }
            // 249
            ASSIGN_DIMEN => {
                if chr_code < SCALED_BASE {
                    self.print_length_param(chr_code - DIMEN_BASE);
                } else {
                    self.print_esc("dimen");
                    self.print_int(chr_code - SCALED_BASE);
                }
            }
            // 1170
            MATH_STYLE => self.print_style(chr_code),
            // 1223
            CHAR_GIVEN => {
                self.print_esc("char");
                self.print_hex(chr_code);
            }
            MATH_GIVEN if self.unicode && !(0..=0x7fff).contains(&chr_code) => {
                let code = crate::xetexcodes::decode_given(chr_code);
                self.print_esc("Umathchar");
                self.print_hex((code >> 21) & 7);
                self.print_hex((code >> 24) & 255);
                self.print_hex(code & 0x1fffff);
            }
            MATH_GIVEN => {
                self.print_esc("mathchar");
                self.print_hex(chr_code);
            }
            // 1231
            DEF_FAMILY => self.print_size(chr_code - MATH_FONT_BASE),
            // 1261
            SET_FONT => {
                self.print_s("select font ");
                let font = self.fnt(chr_code);
                let (name, size, dsize) = (font.name, font.size, font.dsize);
                self.slow_print(name);
                if size != dsize {
                    self.print_s(" at ");
                    self.print_scaled(size);
                    self.print_s("pt");
                }
            }
            // 1295
            UNDEFINED_CS => self.print_s("undefined"),
            CALL => self.print_s("macro"),
            LONG_OUTER_CALL => {
                self.print_esc("long");
                self.print_esc("outer macro");
            }
            // 1346
            EXTENSION => self.print_s("[unknown extension!]"),
            _ => self.print_s("[unknown command code!]"),
        }
    }

    /// 299
    pub fn show_cur_cmd_chr(&mut self) {
        self.begin_diagnostic();
        self.print_nl("{");
        if self.cur_list.mode != self.shown_mode {
            self.print_mode(self.cur_list.mode);
            self.print_s(": ");
            self.shown_mode = self.cur_list.mode;
        }
        self.print_cmd_chr(self.cur_cmd, self.cur_chr);
        if self.tracing_ifs() > 0 && (self.cur_cmd == IF_TEST || self.cur_cmd == FI_OR_ELSE) {
            self.print_condition_trace();
        }
        self.print_char(i32::from(b'}'));
        self.end_diagnostic(false);
    }

    /// 1336
    pub fn init_prim(&mut self) {
        self.no_new_control_sequence = false;
        for (name, command, operand) in parameters() {
            self.primitive(name, command, operand);
        }
        for (name, command, operand) in PRIMITIVES {
            self.primitive(name, command, operand);
            let frozen = match (command, operand) {
                (PAR_END, _) => {
                    // 334
                    self.par_loc = self.cur_val;
                    self.par_token = CS_TOKEN_FLAG + self.par_loc;
                    continue;
                }
                (EXTENSION, WRITE_NODE) => {
                    // 1344
                    self.write_loc = self.cur_val;
                    continue;
                }
                (END_GROUP, _) => FROZEN_END_GROUP,
                (RELAX, _) => FROZEN_RELAX,
                (FI_OR_ELSE, FI_CODE) => FROZEN_FI,
                (SET_FONT, _) => FROZEN_NULL_FONT,
                (CAR_RET, CR_CODE) => FROZEN_CR,
                (LEFT_RIGHT, RIGHT_NOAD) => FROZEN_RIGHT,
                _ => continue,
            };
            // 265, 491, 553, 780, 1188: a permanent copy of the primitive
            self.set_cs_text(frozen, self.cs_text(self.cur_val));
            self.eqtb.set(frozen, self.eqtb.get(self.cur_val));
        }
        if self.config.extended {
            for &(name, command, operand) in extended_primitives(self.config.program) {
                // Keep the internal assignable PDF registers even when the
                // format will explicitly enable the public extension names.
                #[cfg(feature = "luatex")]
                if self.config.program == Program::LuaTex
                    && self.config.lua_bare
                    && name != "directlua"
                    && !name.contains(' ')
                {
                    continue;
                }
                self.primitive(name, command, operand);
                if (command, operand) == (NO_EXPAND, PDF_PRIMITIVE_CODE) {
                    // The mark in front of a primitive that cannot be expanded.
                    self.set_cs_text(FROZEN_PRIMITIVE, self.cs_text(self.cur_val));
                    self.eqtb.set(
                        FROZEN_PRIMITIVE,
                        EqEntry {
                            kind: IGNORE_SPACES as u16,
                            level: LEVEL_ONE as u16,
                            equiv: PRIMITIVE_MARK_CODE,
                        },
                    );
                }
            }
        }
        // 780
        let name = self.new_string("endtemplate");
        self.set_cs_text(FROZEN_END_TEMPLATE, name);
        self.set_cs_text(FROZEN_ENDV, name);
        let endv = EqEntry {
            kind: ENDV as u16,
            level: LEVEL_ONE as u16,
            equiv: NULL_LIST,
        };
        self.eqtb.set(FROZEN_ENDV, endv);
        self.eqtb.set(
            FROZEN_END_TEMPLATE,
            EqEntry {
                kind: END_TEMPLATE as u16,
                ..endv
            },
        );
        self.no_new_control_sequence = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_pdftex_names_are_covered_by_the_transcript() {
        let mut names: Vec<_> = parameters()
            .chain(PRIMITIVES)
            .chain(extended_primitives(Program::PdfTex).iter().copied())
            .map(|(name, ..)| name)
            .collect();
        // Only the newer of the two reference programs defines these.
        // The engine registers the underscore switch and omits the other.
        assert!(names.contains(&"pdfptexuseunderscore"));
        assert!(!names.contains(&"ignoreprimitiveerror"));
        names.retain(|&name| name != "pdfptexuseunderscore");
        names.sort_unstable();
        let mut checked: Vec<_> = include_str!("../tests/programs/pdf_primitives.tex")
            .lines()
            .filter_map(|line| line.strip_prefix("\\probe\\"))
            .map(|name| name.trim_end_matches('%'))
            .collect();
        assert_eq!(checked.pop(), Some("AbsentPrimitiveProbe"));
        assert_eq!(checked, names);
        // Require one successful probe per name. Both programs could report
        // the same TeX error on an invalid test without actually checking it.
        let transcript = include_str!("../tests/programs/pdf_primitives.log");
        let reported: Vec<_> = transcript
            .lines()
            .filter_map(|line| {
                line.strip_prefix("+\\")?
                    .split_once("=[")
                    .map(|pair| pair.0)
            })
            .collect();
        assert_eq!(reported, names);
        assert!(transcript.contains("-\\AbsentPrimitiveProbe=[undefined]"));
    }

    #[test]
    fn printed_names_are_the_inverse_of_the_primitives() {
        for (name, command, operand) in PRIMITIVES {
            match command {
                // `print_style` and `print_size` belong to other parts, fonts
                // are printed as "select font".
                MATH_STYLE | DEF_FAMILY | SET_FONT => {}
                _ => assert_eq!(escaped_name(command, operand), Some(name)),
            }
        }
        assert_eq!(escaped_name(TAB_MARK, 38), None);
        assert_eq!(escaped_name(EXTENSION, 77), None);
    }

    #[test]
    fn primitive_names_are_distinct() {
        let mut names: Vec<&str> = PRIMITIVES.iter().map(|&(name, ..)| name).collect();
        names.extend(GLUE_PAR_NAMES);
        names.extend(INT_PAR_NAMES);
        names.extend(DIMEN_PAR_NAMES);
        names.extend(TOKEN_PARAMETERS.iter().map(|&(name, _)| name));
        let count = names.len();
        assert_eq!(count, 325);
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
    }
}
