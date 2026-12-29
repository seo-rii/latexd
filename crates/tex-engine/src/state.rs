//! The state of the engine.
//!
//! All variables of the program live in [`Engine`]; nothing is global. Field
//! names follow the variables of "TeX: The Program", and the number in a
//! comment is the section that explains them.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use crate::charcodes::CharCodes;
use crate::constants::*;
use crate::encoding::InputEncoding;
use crate::host::{HostSlot, InFile, OutFile, OwnFileUse, ReadRecord};
use crate::lines::{Line, LineShift, PrintedLine};
use crate::paged::Paged;
use crate::pdf::cache::PdfCache;

/// A pointer into node memory, an index of the equivalents table, a token or a
/// character code: the program mixes them freely.
pub type Ptr = i32;
pub type Scaled = i32;

/// Why the engine stopped before the end of the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Halt {
    /// `jump_out` (section 81): a fatal error, or the end of the job.
    JumpOut,
    /// The host asked the engine to stop.
    Cancelled,
}

pub type R<T = ()> = Result<T, Halt>;

/// One word of node memory (section 113). The low half holds `lh`, or the pair
/// `b0`, `b1`, or an integer; the high half holds `rh`, or the pair `b2`, `b3`.
/// A glue ratio uses all 64 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct Word(pub u64);

impl Word {
    pub const ZERO: Word = Word(0);

    #[inline(always)]
    pub fn hh(rh: i32, lh: i32) -> Self {
        Word(((rh as u32 as u64) << 32) | lh as u32 as u64)
    }

    /// `b0`, `b1` and the link half.
    #[inline(always)]
    pub fn typed(b0: i32, b1: i32, rh: i32) -> Self {
        Word(((rh as u32 as u64) << 32) | ((b1 as u16 as u64) << 16) | b0 as u16 as u64)
    }

    #[inline(always)]
    pub fn qqqq(b0: i32, b1: i32, b2: i32, b3: i32) -> Self {
        Word(
            b0 as u16 as u64
                | (b1 as u16 as u64) << 16
                | (b2 as u16 as u64) << 32
                | (b3 as u16 as u64) << 48,
        )
    }

    #[inline(always)]
    pub fn of_int(value: i32) -> Self {
        Word(value as u32 as u64)
    }

    #[inline(always)]
    pub fn of_gr(value: f64) -> Self {
        Word(value.to_bits())
    }

    #[inline(always)]
    pub fn rh(self) -> i32 {
        (self.0 >> 32) as i32
    }

    #[inline(always)]
    pub fn lh(self) -> i32 {
        self.0 as u32 as i32
    }

    #[inline(always)]
    pub fn int(self) -> i32 {
        self.0 as u32 as i32
    }

    #[inline(always)]
    pub fn gr(self) -> f64 {
        f64::from_bits(self.0)
    }

    #[inline(always)]
    pub fn b0(self) -> i32 {
        i32::from(self.0 as u16)
    }

    #[inline(always)]
    pub fn b1(self) -> i32 {
        i32::from((self.0 >> 16) as u16)
    }

    #[inline(always)]
    pub fn b2(self) -> i32 {
        i32::from((self.0 >> 32) as u16)
    }

    #[inline(always)]
    pub fn b3(self) -> i32 {
        i32::from((self.0 >> 48) as u16)
    }

    #[inline(always)]
    pub fn with_rh(self, rh: i32) -> Self {
        Word((self.0 & 0xFFFF_FFFF) | ((rh as u32 as u64) << 32))
    }

    #[inline(always)]
    pub fn with_lh(self, lh: i32) -> Self {
        Word((self.0 & !0xFFFF_FFFF) | lh as u32 as u64)
    }

    #[inline(always)]
    pub fn with_b0(self, b0: i32) -> Self {
        Word((self.0 & !0xFFFF) | b0 as u16 as u64)
    }

    #[inline(always)]
    pub fn with_b1(self, b1: i32) -> Self {
        Word((self.0 & !0xFFFF_0000) | ((b1 as u16 as u64) << 16))
    }
}

/// One entry of the table of equivalents (section 221). Integers and dimensions
/// are kept in `equiv`, so the separate array `xeq_level` is not needed: `level`
/// serves all regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EqEntry {
    pub kind: u16,
    pub level: u16,
    pub equiv: i32,
}

impl EqEntry {
    /// The line in the boundary entry of a group.
    pub fn line(self) -> Line {
        Line {
            number: self.equiv,
            file: u32::from(self.kind),
        }
    }

    pub fn set_line(&mut self, line: Line) {
        self.equiv = line.number;
        self.kind = line.file as u16;
    }
}

/// One control sequence name (section 256): chain link and string number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HashEntry {
    pub next: i32,
    pub text: i32,
}

/// One entry of the save stack (section 268).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SaveEntry {
    /// `save_type`
    pub kind: i32,
    /// `save_level`
    pub level: i32,
    /// `save_index`, or the integer `saved(k)`
    pub index: i32,
    /// The table entry that `restore_old_value` puts back.
    pub old: EqEntry,
}

/// `list_state_record` (section 212).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ListState {
    pub mode: i32,
    pub head: Ptr,
    pub tail: Ptr,
    pub prev_graf: i32,
    pub mode_line: Line,
    /// `aux` split into its uses. `prev_depth` in vertical modes.
    pub prev_depth: Scaled,
    /// `space_factor` and `clang` in horizontal modes.
    pub space_factor: i32,
    pub clang: i32,
    /// `incompleat_noad` in math mode.
    pub incompleat_noad: Ptr,
    /// The `\left` or `\middle` noad after which the current segment of a
    /// `\left`...`\right` group starts.
    pub delim_ptr: Ptr,
    /// Kinds of the text segments that are open in the current paragraph, as far as
    /// it has been broken into lines (`texxet.rs`). While a display interrupts the
    /// paragraph, the enclosing vertical list keeps them.
    pub open_segments: Ptr,
    /// In a vertical list: size and glue of the line before the current display.
    pub display_frame: Ptr,
}

/// `in_state_record` (section 300).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InState {
    pub state: i32,
    /// Also `token_type`.
    pub index: i32,
    pub start: i32,
    pub loc: i32,
    /// Also `param_start`.
    pub limit: i32,
    pub name: i32,
}

/// Everything known about one loaded font (sections 549 and 550).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Font {
    /// `font_check`: the checksum of the TFM file as four bytes.
    pub check: Word,
    pub size: Scaled,
    pub dsize: Scaled,
    pub params: i32,
    pub name: i32,
    pub area: i32,
    pub bc: i32,
    pub ec: i32,
    pub glue: Ptr,
    pub used: bool,
    pub hyphen_char: i32,
    pub skew_char: i32,
    pub bchar_label: i32,
    pub bchar: i32,
    pub false_bchar: i32,
    pub char_base: i32,
    pub width_base: i32,
    pub height_base: i32,
    pub depth_base: i32,
    pub italic_base: i32,
    pub lig_kern_base: i32,
    pub kern_base: i32,
    pub exten_base: i32,
    pub param_base: i32,
    /// Microtype data; `None` until a code is assigned.
    pub micro: Option<Arc<FontMicro>>,
    /// Native fonts share their immutable file and shaping plan across snapshots.
    #[cfg(feature = "opentype")]
    pub native: Option<Arc<NativeFont>>,
}

/// Native font definitions in XDV identify the file and the face within it.
#[cfg(feature = "opentype")]
#[derive(Debug, PartialEq)]
pub struct NativeFont {
    pub path: Arc<str>,
    pub instance: tex_opentype::Instance,
}

/// Text and glyph positions of a native word. Glyph clusters are byte
/// offsets in the original UTF-8 string. Each scalar has a source origin.
#[cfg(feature = "opentype")]
#[derive(Debug, PartialEq)]
pub struct NativeWord {
    /// Math characters already carry the chosen glyph. Text shaping must
    /// never substitute or merge them with neighbouring atoms.
    pub is_math: bool,
    pub font: i32,
    pub text: Arc<str>,
    pub origins: Arc<[u32]>,
    pub glyphs: Arc<[tex_opentype::Glyph]>,
}

/// An error message, for a program that shows it to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorRecord {
    /// The message without `!`, in one line.
    pub message: String,
    /// The lines of input that follow it in the transcript.
    pub context: String,
    /// The innermost open file, or `None` for the terminal.
    pub file: Option<Arc<str>>,
    pub line: i32,
    pub place: ErrorPlace,
}

/// Where an error message is in the transcript, and the file of its line number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ErrorPlace {
    pub start: usize,
    pub message_end: usize,
    pub end: usize,
    /// As in [`Line`].
    pub file: u32,
}

/// What the pdfTeX microtypography primitives add to a font. Each table of codes
/// is empty as long as all codes have their default value.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FontMicro {
    pub lp_code: Vec<i32>,
    pub rp_code: Vec<i32>,
    pub ef_code: Vec<i32>,
    pub kn_bs_code: Vec<i32>,
    pub st_bs_code: Vec<i32>,
    pub sh_bs_code: Vec<i32>,
    pub kn_bc_code: Vec<i32>,
    pub kn_ac_code: Vec<i32>,
    /// Expansion limits and step, in thousandths; zero step means none.
    pub stretch: i32,
    pub shrink: i32,
    pub step: i32,
    pub auto_expand: bool,
    /// The instances of this font at both limits, and all instances so far.
    pub stretch_font: i32,
    pub shrink_font: i32,
    pub instances: Vec<i32>,
    /// The glyphs of this font are those of `base_font`. An instance is expanded
    /// by `expand_ratio` thousandths, which is not zero.
    pub base_font: i32,
    pub expand_ratio: i32,
    /// A letterspaced font has this many thousandths of its quad added to the
    /// width of each character, one half on each side.
    pub letter_space: Option<i32>,
    /// The font comes from `\pdfcopyfont` or is an instance of such a font.
    pub is_copy: bool,
}

/// The hyphenation trie and exceptions in the form used while typesetting
/// (sections 921, 926).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HyphTables {
    pub trie: Vec<Word>,
    /// Sorted lowercase codes assigned to packed trie slots 256 and up.
    pub alphabet: Vec<i32>,
    pub hyf_distance: Vec<i32>,
    pub hyf_num: Vec<i32>,
    pub hyf_next: Vec<i32>,
    pub op_start: Vec<i32>,
    pub trie_max: i32,
    /// Number of the last trie operation.
    pub trie_op_ptr: i32,
    pub trie_not_ready: bool,
    /// Lowercase codes saved per language by `\savinghyphcodes`.
    /// A direct table for 0..256 followed by triples (start, end, delta)
    /// for the runs of letters above 255.
    pub hyph_codes: BTreeMap<i32, Vec<i32>>,
}

/// Exception dictionary (section 926): string number and position list.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HyphExceptions {
    pub word: Vec<i32>,
    pub list: Vec<Ptr>,
    pub count: i32,
}

/// Pattern compilation data that exists only while a format is made (sections
/// 943, 947, 950).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrieBuild {
    pub limit: i32,
    pub trie_op_hash: Vec<i32>,
    pub trie_used: Vec<i32>,
    pub trie_op_lang: Vec<i32>,
    pub trie_op_val: Vec<i32>,
    pub trie_c: Vec<i32>,
    pub trie_o: Vec<i32>,
    pub trie_l: Vec<i32>,
    pub trie_r: Vec<i32>,
    pub trie_ptr: i32,
    pub trie_hash: Vec<i32>,
    pub trie_taken: Vec<bool>,
    pub trie_min: Vec<i32>,
}

/// The program whose primitives and character set the engine has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Program {
    /// Characters are bytes and fonts come from TFM files.
    #[default]
    PdfTex,
    /// Characters are Unicode code points, and OpenType fonts can be used directly.
    XeTex,
    /// Unicode input and the experimental embedded Lua interface.
    #[cfg(feature = "luatex")]
    LuaTex,
}

/// Limits and switches that do not change while a job runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// A format belongs to one program.
    pub program: Program,
    /// Write an XDV file instead of a PDF file (XeTeX).
    pub xdv: bool,
    /// Write PDF like DVI output with xdvipdfmx after it, which executes `\special`.
    /// XeTeX always does.
    pub dvipdfmx: bool,
    /// Build a format (`INITEX`).
    pub ini: bool,
    /// Provide the e-TeX and pdfTeX primitives from the start.
    pub extended: bool,
    /// Start Lua INITEX with directlua only. The format enables its own
    /// extension commands using tex.enableprimitives.
    #[cfg(feature = "luatex")]
    pub lua_bare: bool,
    /// Opt into package initialization with a larger per-call VM budget.
    /// The host still mediates file reads. Writes stay in the private cache.
    #[cfg(feature = "luatex")]
    pub lua_large_modules: bool,
    pub job_name: Option<String>,
    pub error_line: i32,
    pub half_error_line: i32,
    pub max_print_line: i32,
    /// Size of the DVI buffer of the original program; it limits how far back the
    /// movement optimization looks (section 615).
    pub dvi_buf_size: i32,
    /// Seconds since 1970-01-01 UTC, for the document date.
    pub epoch_seconds: i64,
    /// Logical time added after each `\pdfelapsedtime` read, in 1/65536 seconds.
    /// Zero freezes the logical clock. A host can supply its own elapsed ticks.
    pub timer_step: u32,
    pub interaction: i32,
    /// `\shellescape` status: 0 disabled, 1 enabled, 2 restricted.
    pub shell_escape: i32,
    /// Print tabs and the characters 128 to 255 as they are instead of in `^^`
    /// notation, like the formats of TeX Live.
    pub eight_bit: bool,
    /// Stop after this many `\shipout`s without an end (0: no limit).
    pub max_pages: i32,
    /// Set `stop_requested` after each page, so that the caller can take a snapshot.
    pub stop_after_pages: bool,
    /// Set `stop_requested` after this many commands (0: never).
    pub stop_after_commands: u32,
    /// Do not write the PDF file at the end; `Engine::write_pdf_file` does it.
    pub defer_pdf: bool,
    /// Go on where the original asks a person or ends the job: without a missing
    /// input file, with an empty answer to `\read`, and with `closing_line` if the
    /// main file has no end.
    pub unattended: bool,
    pub closing_line: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            program: Program::default(),
            xdv: false,
            dvipdfmx: false,
            ini: false,
            extended: true,
            #[cfg(feature = "luatex")]
            lua_bare: false,
            #[cfg(feature = "luatex")]
            lua_large_modules: false,
            job_name: None,
            error_line: DEFAULT_ERROR_LINE,
            half_error_line: DEFAULT_HALF_ERROR_LINE,
            max_print_line: DEFAULT_MAX_PRINT_LINE,
            dvi_buf_size: 16384,
            epoch_seconds: 0,
            timer_step: 1,
            interaction: NONSTOP_MODE,
            shell_escape: 0,
            eight_bit: true,
            max_pages: 0,
            stop_after_pages: false,
            stop_after_commands: 0,
            defer_pdf: false,
            unattended: false,
            closing_line: "\\end".to_owned(),
        }
    }
}

/// The whole engine. Cloning copies the page tables too; use
/// [`Engine::snapshot`] to share them instead.
#[derive(Clone)]
pub struct Engine {
    pub config: Arc<Config>,
    /// The program has Unicode characters.
    pub unicode: bool,
    #[cfg(feature = "luatex")]
    pub(crate) lua: crate::luatex::Job,
    #[cfg(feature = "luatex")]
    pub(crate) last_named_cs: Option<Ptr>,
    pub host: HostSlot,
    /// Results of the PDF writer for its next files.
    pub pdf_cache: PdfCache,

    // --- large tables ---
    /// Node memory (116).
    pub mem: Paged<Word>,
    /// Source origin of each word of `mem`: see `crate::origin`.
    pub org: Paged<u32>,
    /// Table of equivalents (253), index 0 unused.
    pub eqtb: Paged<EqEntry>,
    /// Codes of the characters from 256 on.
    pub char_codes: CharCodes,
    /// Names of control sequences (256), index = position in `eqtb`.
    pub hash: Paged<HashEntry>,
    /// First control sequence of each hash bucket.
    pub hash_bucket: Paged<i32>,
    /// Characters of all strings (39).
    pub str_pool: Paged<u8>,
    pub str_start: Paged<i32>,
    /// Font data (549).
    pub font_info: Paged<Word>,

    // --- strings (39) ---
    pub pool_ptr: i32,
    pub str_ptr: i32,
    pub init_pool_ptr: i32,
    pub init_str_ptr: i32,

    // --- terminal, log and input files (26, 30, 32, 54) ---
    pub name_of_file: String,
    pub buffer: Vec<u8>,
    pub first: i32,
    pub last: i32,
    pub max_buf_stack: i32,
    /// Lines typed at the terminal, for jobs that read from it.
    pub term_in: VecDeque<Vec<u8>>,
    pub term_out: Vec<u8>,
    pub log_file: Vec<u8>,
    pub selector: i32,
    pub dig: [i32; 23],
    pub tally: i32,
    pub term_offset: i32,
    pub file_offset: i32,
    /// Characters of a context line. XeTeX keeps no more than 16 bits of them.
    pub trick_buf: Vec<u16>,
    pub trick_count: i32,
    pub first_count: i32,

    // --- errors (73, 76, 79, 96, 104) ---
    pub interaction: i32,
    pub deletions_allowed: bool,
    pub set_box_allowed: bool,
    pub history: i32,
    /// How often `history` became at least `WARNING_ISSUED`.
    pub warnings: u32,
    pub error_count: i32,
    /// How often the engine has answered for a person.
    pub answer_count: u32,
    pub has_closing_line: bool,
    /// All error messages of the job.
    pub errors: Vec<ErrorRecord>,
    /// Length of the transcript when the last error message began.
    pub message_start: usize,
    pub help_line: Vec<&'static str>,
    pub use_err_help: bool,
    pub ok_to_interrupt: bool,
    pub arith_error: bool,
    pub remainder: Scaled,

    // --- node memory (115 to 124) ---
    pub temp_ptr: Ptr,
    /// Next free address of the low region.
    pub lo_mem_max: Ptr,
    /// Last used address of the high region.
    pub mem_end: Ptr,
    pub var_used: i32,
    pub dyn_used: i32,
    pub avail: Ptr,
    /// Free lists of the low region, one per node size.
    pub free_nodes: Vec<Ptr>,

    // --- displaying (173, 181) ---
    pub font_in_short_display: i32,
    pub depth_threshold: i32,
    pub breadth_max: i32,

    // --- semantic nest (213) ---
    pub nest: Vec<ListState>,
    pub cur_list: ListState,
    pub max_nest_stack: i32,
    pub shown_mode: i32,

    // --- equivalents, hash, save stack (246 to 286) ---
    pub old_setting: i32,
    pub sys_time: i32,
    pub sys_day: i32,
    pub sys_month: i32,
    pub sys_year: i32,
    /// Next free position of the hash region, counted upwards from `HASH_BASE`.
    pub hash_used: Ptr,
    pub no_new_control_sequence: bool,
    pub cs_count: i32,
    pub save_stack: Vec<SaveEntry>,
    pub save_ptr: i32,
    pub max_save_stack: i32,
    pub cur_level: i32,
    pub cur_group: i32,
    pub cur_boundary: i32,
    pub mag_set: i32,

    // --- the current token (297) ---
    pub cur_cmd: i32,
    pub cur_chr: i32,
    pub cur_cs: Ptr,
    pub cur_tok: i32,
    /// Source origin of the current token.
    pub cur_org: u32,

    // --- input stack (301 to 310) ---
    pub input_stack: Vec<InState>,
    pub cur_input: InState,
    pub max_in_stack: i32,
    pub in_open: i32,
    pub open_parens: i32,
    /// How files that are opened from now on stand for characters.
    pub default_encoding: InputEncoding,
    /// Files being read, index 1 to `in_open`; index 0 is unused.
    pub input_file: Vec<Option<InFile>>,
    /// Origin of the first character of the current line, same index.
    pub line_org: Vec<u32>,
    pub line: i32,
    pub line_stack: Vec<i32>,
    /// Where the transcript and the terminal show line numbers.
    pub log_lines: Vec<PrintedLine>,
    pub term_lines: Vec<PrintedLine>,
    /// How often a macro has done something else with a line number, for each file.
    pub line_uses: Vec<u32>,
    /// Changes that the stored line numbers of a snapshot do not have yet.
    pub line_shifts: Vec<LineShift>,
    /// What was open when each input level started, for `\tracingnesting`.
    pub level_start: Vec<crate::etrace::OpenedInside>,
    pub scanner_status: i32,
    pub warning_index: Ptr,
    pub def_ref: Ptr,
    pub param_stack: Vec<Ptr>,
    pub max_param_stack: i32,
    pub align_state: i32,
    pub base_ptr: i32,
    pub par_loc: Ptr,
    pub par_token: i32,
    pub force_eof: bool,
    /// Marks of class 0 (382), index `TOP_MARK_CODE` to `SPLIT_BOT_MARK_CODE`.
    pub cur_mark: [Ptr; 5],
    /// Marks of the other classes.
    pub class_marks: BTreeMap<i32, [Ptr; 5]>,
    pub long_state: i32,
    pub pstack: [Ptr; 9],

    // --- scanning (410 to 489) ---
    pub cur_val: i32,
    pub cur_val_level: i32,
    pub radix: i32,
    pub cur_order: i32,
    pub read_file: Vec<Option<InFile>>,
    pub read_open: Vec<i32>,
    pub cond_ptr: Ptr,
    pub if_limit: i32,
    pub cur_if: i32,
    pub if_line: Line,
    pub skip_line: Line,
    /// Depth of `\csname` scanning, for `\ifincsname`.
    pub in_csname: i32,

    // --- file names (512 to 532) ---
    pub cur_name: i32,
    pub cur_area: i32,
    pub cur_ext: i32,
    pub area_delimiter: i32,
    pub ext_delimiter: i32,
    /// Inside a quoted part of a file name.
    pub quoted_filename: bool,
    pub name_in_progress: bool,
    pub job_name: i32,
    pub log_opened: bool,
    pub output_file_name: i32,
    pub log_name: i32,

    // --- fonts (549) ---
    pub fonts: Arc<Vec<Font>>,
    #[cfg(feature = "opentype")]
    pub native_words: crate::chunked::Chunked<Arc<NativeWord>>,
    /// A nonempty XeTeX line break locale enables Unicode break opportunities.
    #[cfg(feature = "opentype")]
    pub unicode_line_breaks: bool,
    #[cfg(feature = "opentype")]
    pub(crate) line_break_style: crate::nativeword::BreakStyle,
    pub fmem_ptr: i32,
    pub font_ptr: i32,

    // --- shipping out (592 to 616) ---
    pub ship: crate::ship::ShipState,

    // --- packaging (646 to 661) ---
    pub total_stretch: [Scaled; 4],
    pub total_shrink: [Scaled; 4],
    pub last_badness: i32,
    pub adjust_tail: Ptr,
    pub pre_adjust_tail: Ptr,
    pub pack_begin_line: Line,

    // --- math (719, 724, 764) ---
    pub cur_mlist: Ptr,
    pub cur_style: i32,
    pub cur_size: i32,
    pub cur_mu: Scaled,
    pub mlist_penalties: bool,
    pub cur_f: i32,
    pub cur_c: i32,
    pub cur_i: Word,

    // --- alignment (770) ---
    pub cur_align: Ptr,
    pub cur_span: Ptr,
    pub cur_loop: Ptr,
    pub align_ptr: Ptr,
    pub cur_head: Ptr,
    pub cur_tail: Ptr,

    // --- line breaking (814 to 872) ---
    pub just_box: Ptr,
    pub par: crate::linebreak::ParState,

    // --- hyphenation (892 to 950) ---
    pub hyphen: crate::hyph::HyphState,
    pub cur_lang: i32,
    pub l_hyf: i32,
    pub r_hyf: i32,
    pub hyph: Arc<HyphTables>,
    pub hyph_exc: Arc<HyphExceptions>,
    pub trie_build: Option<Arc<TrieBuild>>,

    // --- page breaking (971 to 989) ---
    pub best_height_plus_depth: Scaled,
    pub page_tail: Ptr,
    pub page_contents: i32,
    pub page_max_depth: Scaled,
    pub best_page_break: Ptr,
    pub least_page_cost: i32,
    pub best_size: Scaled,
    /// Index 0 is `page_goal`, 1 `page_total`, 6 `page_shrink`, 7 `page_depth`.
    pub page_so_far: [Scaled; 8],
    pub last_glue: Ptr,
    pub last_penalty: i32,
    pub last_kern: Scaled,
    /// Type of the last node of the page, for `\lastnodetype`.
    pub last_node_type: i32,
    pub insert_penalties: i32,
    pub output_active: bool,
    /// Items saved by `\savingvdiscards`: page discards, split discards, and the
    /// last node of the page discards.
    pub disc_ptr: [Ptr; 3],

    // --- main control (1032 to 1345) ---
    /// `main_control` returns before it fetches the next command, but not in the output
    /// routine.
    pub stop_requested: bool,
    /// Counts the calls of `Engine::poll`, which asks the host now and then.
    pub poll_count: u32,
    /// Nesting of `expand` and of expressions, checked against a limit.
    pub expand_depth: i32,
    /// Nesting of `scan_something_internal`, checked against the same limit.
    pub quantity_depth: i32,
    pub main_f: i32,
    pub main_i: Word,
    pub main_j: Word,
    pub main_k: i32,
    pub main_p: Ptr,
    pub main_s: i32,
    pub bchar: i32,
    pub false_bchar: i32,
    pub cancel_boundary: bool,
    pub ins_disc: bool,
    /// Characters of the ligature being built: `cur_l`, `cur_r`, ... (907). They
    /// are shared by `main_control` and `reconstitute`.
    pub cur_l: i32,
    pub cur_r: i32,
    pub cur_q: Ptr,
    pub lig_stack: Ptr,
    pub ligature_present: bool,
    pub lft_hit: bool,
    pub rt_hit: bool,
    pub cur_box: Ptr,
    pub after_token: i32,
    pub after_token_org: u32,
    pub long_help_seen: bool,
    pub format_ident: i32,
    pub write_file: Vec<Option<OutFile>>,
    /// Index 0 to 17, as in section 1342.
    pub write_open: Vec<bool>,
    pub write_loc: Ptr,

    // --- files of the job ---
    /// Files written and closed by this job, by name.
    pub outputs: BTreeMap<String, Arc<[u8]>>,
    /// In the order of the job.
    pub own_file_uses: Vec<OwnFileUse>,
    /// Every file the job asked for, in order, with the answer it got.
    pub reads: Vec<ReadRecord>,
    pub origins: crate::origin::OriginTable,

    /// State of the e-TeX and pdfTeX extensions.
    pub pdf: crate::pdfstate::PdfState,
}
