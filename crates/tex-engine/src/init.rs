//! Initialization and the main program (parts 1 and 51).
//!
//! The original is one program that starts with `initialize` or with a format
//! file, reads the first line, runs `main_control` and cleans up. Here
//! [`Engine::initex`] and `Engine::from_format` make an engine that is ready for
//! its first line, and [`Engine::run`] does the rest.

use std::sync::Arc;

use crate::constants::*;
use crate::files::BANNER;
use crate::host::Host;
use crate::lines::Line;
use crate::paged::Paged;
use crate::ship::ShipState;
use crate::state::*;
use crate::strings::EMPTY_STRING;

/// `eqtb[undefined_control_sequence]` (222). It is also the content of every
/// entry that was never touched.
const UNDEFINED_ENTRY: EqEntry = EqEntry {
    kind: UNDEFINED_CS as u16,
    level: LEVEL_ZERO as u16,
    equiv: NULL,
};

/// Reported as the size of the tables that grow when needed (1334).
const NO_LIMIT: i32 = MAX_HALFWORD;

const fn level_one_entry(kind: i32, equiv: i32) -> EqEntry {
    EqEntry {
        kind: kind as u16,
        level: LEVEL_ONE as u16,
        equiv,
    }
}

impl Engine {
    /// 1332: `INITEX`, ready for the first line. The primitives are defined, and no
    /// format is loaded. `config.ini` is switched on.
    ///
    /// A value from 0 to 3 in `config.interaction` replaces the interaction mode
    /// that the program starts with (`error_stop_mode`); any other value keeps it.
    pub fn initex(config: Config, host: Option<Box<dyn Host + Send>>) -> Box<Engine> {
        let config = Config {
            ini: true,
            ..config
        };
        let mut engine = Engine::blank(config, host);
        engine.history = FATAL_ERROR_STOP;
        engine.initialize();
        engine.get_strings_started();
        engine.name_permanent_entries();
        engine.init_prim();
        engine.init_str_ptr = engine.str_ptr;
        engine.init_pool_ptr = engine.pool_ptr;
        engine.fix_date_and_time();
        engine.choose_interaction();
        engine
    }

    /// Applies `config.interaction` if it is one of the four modes.
    pub(crate) fn choose_interaction(&mut self) {
        if (BATCH_MODE..=ERROR_STOP_MODE).contains(&self.config.interaction) {
            self.interaction = self.config.interaction;
        }
    }

    /// 4, 8
    pub fn initialize(&mut self) {
        self.set_initial_values();
        self.initialize_table_entries();
    }

    /// "Set initial values of key variables": what is needed with and without a
    /// format file.
    pub(crate) fn set_initial_values(&mut self) {
        // 74
        self.interaction = ERROR_STOP_MODE;
        // 77
        self.deletions_allowed = true;
        self.set_box_allowed = true;
        self.error_count = 0;
        // 80
        self.help_line.clear();
        self.use_err_help = false;
        // 97
        self.ok_to_interrupt = true;
        // 215
        self.nest.clear();
        self.max_nest_stack = 0;
        self.cur_list = ListState {
            mode: VMODE,
            head: CONTRIB_HEAD,
            tail: CONTRIB_HEAD,
            prev_depth: IGNORE_DEPTH,
            ..ListState::default()
        };
        self.shown_mode = 0;
        self.start_new_page();
        // 222: the entries that are never touched need no memory in snapshots.
        self.eqtb = Paged::new(UNDEFINED_ENTRY, EQTB_SIZE as usize + 1);
        // 254
        for k in INT_BASE..=EQTB_SIZE {
            self.set_eq_level(k, LEVEL_ONE);
        }
        // 257
        self.no_new_control_sequence = true;
        self.hash = Paged::new(
            HashEntry::default(),
            UNDEFINED_CONTROL_SEQUENCE as usize + 1,
        );
        self.hash_bucket = Paged::new(0, HASH_BUCKETS as usize);
        self.hash_used = HASH_BASE;
        self.cs_count = 0;
        // 272
        self.save_ptr = 0;
        self.cur_level = LEVEL_ONE;
        self.cur_group = BOTTOM_LEVEL;
        self.cur_boundary = 0;
        self.max_save_stack = 0;
        // 287
        self.mag_set = 0;
        // 383
        self.cur_mark = [NULL; 5];
        self.class_marks.clear();
        self.disc_ptr = [NULL; 3];
        // 439
        self.cur_val = 0;
        self.cur_val_level = INT_VAL;
        self.radix = 0;
        self.cur_order = NORMAL;
        // 481
        self.read_open.fill(CLOSED);
        // 490
        self.cond_ptr = NULL;
        self.if_limit = NORMAL;
        self.cur_if = 0;
        self.if_line = Line::default();
        // 551: `used` is false in every new `Font`.
        // 593, 596, 606
        self.ship = ShipState::default();
        self.ship.last_bop = -1;
        self.ship.cur_s = -1;
        // 648
        self.adjust_tail = NULL;
        self.pre_adjust_tail = NULL;
        self.last_badness = 0;
        // 662
        self.pack_begin_line = Line::default();
        // 771
        self.align_ptr = NULL;
        self.cur_align = NULL;
        self.cur_span = NULL;
        self.cur_loop = NULL;
        self.cur_head = NULL;
        self.cur_tail = NULL;
        // 990
        self.output_active = false;
        self.insert_penalties = 0;
        // 1033
        self.ligature_present = false;
        self.cancel_boundary = false;
        self.lft_hit = false;
        self.rt_hit = false;
        self.ins_disc = false;
        // 1267
        self.after_token = 0;
        self.after_token_org = 0;
        // 1282
        self.long_help_seen = false;
        // 1300
        self.format_ident = 0;
        // 1343
        self.write_open.fill(false);
    }

    /// "Initialize table entries": `INITEX` only.
    fn initialize_table_entries(&mut self) {
        // 164, 790, 797, 820, 981, 988
        self.init_static_memory();
        // 222: see `set_initial_values`.
        // 228
        for k in GLUE_BASE..LOCAL_BASE {
            self.eqtb.set(k, level_one_entry(GLUE_REF, ZERO_GLUE));
        }
        let count = self.glue_ref_count(ZERO_GLUE) + LOCAL_BASE - GLUE_BASE;
        self.set_glue_ref_count(ZERO_GLUE, count);
        // 232
        for k in PAR_SHAPE_LOC..OUTPUT_ROUTINE_LOC {
            self.eqtb.set(k, level_one_entry(SHAPE_REF, NULL));
        }
        for k in BOX_BASE..CUR_FONT_LOC {
            self.eqtb.set(k, level_one_entry(BOX_REF, NULL));
        }
        for k in CUR_FONT_LOC..CAT_CODE_BASE {
            self.eqtb.set(k, level_one_entry(DATA, NULL_FONT));
        }
        for k in CAT_CODE_BASE..INT_BASE {
            self.eqtb.set(k, level_one_entry(DATA, 0));
        }
        self.set_ascii_codes();
        // 240
        for k in INT_BASE..DEL_CODE_BASE {
            self.set_equiv(k, 0);
        }
        self.set_int_par(MAG_CODE, 1000);
        self.set_int_par(TOLERANCE_CODE, 10000);
        self.set_int_par(SHOW_STREAM_CODE, -1); // 0 is a stream
        self.set_int_par(HANG_AFTER_CODE, 1);
        self.set_int_par(MAX_DEAD_CYCLES_CODE, 25);
        self.set_int_par(ESCAPE_CHAR_CODE, i32::from(b'\\'));
        self.set_int_par(END_LINE_CHAR_CODE, CARRIAGE_RETURN);
        for k in 0..256 {
            self.set_equiv(DEL_CODE_BASE + k, -1);
        }
        self.set_equiv(DEL_CODE_BASE + i32::from(b'.'), 0);
        // 250
        for k in DIMEN_BASE..=EQTB_SIZE {
            self.set_equiv(k, 0);
        }
        if self.config.extended {
            self.set_initial_pdf_parameters();
        }
        // 258: the hash table is empty already.
        self.set_eq_type(FROZEN_DONT_EXPAND, DONT_EXPAND);
        // 552
        self.font_ptr = NULL_FONT;
        self.fmem_ptr = 7;
        self.fonts = Arc::new(vec![Font {
            area: EMPTY_STRING,
            hyphen_char: i32::from(b'-'),
            skew_char: -1,
            bchar_label: NON_ADDRESS,
            bchar: NON_CHAR,
            false_bchar: NON_CHAR,
            bc: 1,
            ec: 0,
            glue: NULL,
            params: 7,
            param_base: -1,
            ..Font::default()
        }]);
        self.font_info.ensure(6);
        for k in 0..=6 {
            self.font_info.set(k, Word::ZERO);
        }
        // 928, 946, 951
        self.init_hyph_tables();
        // 1369
        self.eqtb.set(END_WRITE, level_one_entry(OUTER_CALL, NULL));
    }

    /// The loops of section 232 that follow the ASCII code.
    fn set_ascii_codes(&mut self) {
        for k in 0..256 {
            self.set_equiv(CAT_CODE_BASE + k, OTHER_CHAR);
            self.set_equiv(MATH_CODE_BASE + k, k);
            self.set_equiv(SF_CODE_BASE + k, 1000);
        }
        for (c, code) in [
            (CARRIAGE_RETURN, CAR_RET),
            (i32::from(b' '), SPACER),
            (i32::from(b'\\'), ESCAPE),
            (i32::from(b'%'), COMMENT),
            (INVALID_CODE, INVALID_CHAR),
            (NULL_CODE, IGNORE),
        ] {
            self.set_equiv(CAT_CODE_BASE + c, code);
        }
        for k in b'0'..=b'9' {
            let k = i32::from(k);
            self.set_equiv(MATH_CODE_BASE + k, k + VAR_CODE);
        }
        for k in b'A'..=b'Z' {
            let upper = i32::from(k);
            let lower = i32::from(k.to_ascii_lowercase());
            for c in [upper, lower] {
                self.set_equiv(CAT_CODE_BASE + c, LETTER);
                self.set_equiv(MATH_CODE_BASE + c, c + VAR_CODE + 0x100);
                self.set_equiv(LC_CODE_BASE + c, lower);
                self.set_equiv(UC_CODE_BASE + c, upper);
            }
            self.set_equiv(SF_CODE_BASE + upper, 999);
        }
        if self.unicode {
            for p in MATH_CODE_BASE..MATH_CODE_BASE + 256 {
                self.set_equiv(p, crate::xetexcodes::extend_math(self.equiv(p)));
            }
        }
    }

    /// The table entries that are names. The book finds them in the string pool
    /// file; here the pool must exist first.
    fn name_permanent_entries(&mut self) {
        // 258
        let name = self.new_string("notexpanded:");
        self.set_cs_text(FROZEN_DONT_EXPAND, name);
        // 552
        self.fnt_mut(NULL_FONT).name = self.new_string("nullfont");
        // 1216
        let name = self.new_string("inaccessible");
        self.set_cs_text(FROZEN_PROTECTION, name);
        // 1301
        self.format_ident = self.new_string(" (INITEX)");
        // 1369
        let name = self.new_string("endwrite");
        self.set_cs_text(END_WRITE, name);
    }

    /// 1332: runs a whole job and returns `history`. `first_line` is what the user
    /// types after the `**` prompt; further lines come from `term_in`.
    ///
    /// The book loads a format when the line starts with `&`. Our caller has chosen
    /// between `initex` and `from_format` before, so that name is only skipped.
    pub fn run(&mut self, first_line: &str) -> i32 {
        self.term_in.push_front(first_line.as_bytes().to_vec());
        match self.start_job() {
            Ok(false) => {}
            Ok(true) => {
                self.history = SPOTLESS;
                let result = self.process_job();
                self.end_job(result);
            }
            Err(halt) => self.end_job(Err(halt)),
        }
        self.history
    }

    /// The part of section 1332 before `main_control`. False if there is no input.
    pub(crate) fn start_job(&mut self) -> R<bool> {
        self.history = FATAL_ERROR_STOP;
        // 55
        self.selector = TERM_ONLY;
        self.tally = 0;
        self.term_offset = 0;
        self.file_offset = 0;
        // 528
        self.job_name = 0;
        self.name_in_progress = false;
        self.log_opened = false;
        // 533
        self.output_file_name = 0;
        self.print_program_name();
        // 1337
        self.init_input_routines();
        if !self.init_terminal() {
            return Ok(false);
        }
        self.finish_first_line();
        self.skip_format_name();
        self.put_end_line_char();
        self.fix_date_and_time();
        self.initial_random_seed();
        // 75
        self.selector = if self.interaction == BATCH_MODE {
            NO_PRINT
        } else {
            TERM_ONLY
        };
        let InState { loc, limit, .. } = self.cur_input;
        if loc < limit && self.cat_code(i32::from(self.buffer[loc as usize])) != ESCAPE {
            self.start_input()?;
        }
        Ok(true)
    }

    fn process_job(&mut self) -> R {
        self.main_control()?;
        if self.stop_requested {
            return Ok(());
        }
        self.final_cleanup()
    }

    /// The part of section 1332 behind `end_of_TEX`.
    pub(crate) fn end_job(&mut self, result: R) {
        if result == Err(Halt::Cancelled) {
            self.history = FATAL_ERROR_STOP;
        }
        if self.close_files_and_terminate().is_err() {
            self.history = FATAL_ERROR_STOP;
        }
    }

    /// 61. If the first line asks for a format, the original program has none at
    /// this point.
    fn print_program_name(&mut self) {
        self.term_out.extend_from_slice(BANNER.as_bytes());
        let first_character = self.term_in.iter().flatten().find(|&&c| c != b' ');
        let loads_format = first_character == Some(&b'&');
        if self.format_ident != 0 && !loads_format {
            self.slow_print(self.format_ident);
            self.print_ln();
        } else if self.config.ini {
            self.term_out.extend_from_slice(b" (INITEX)\n");
        } else {
            self.term_out.extend_from_slice(b" (no format preloaded)\n");
        }
    }

    /// 524, 1337: moves `loc` behind the name of a format file. The name stays in
    /// the buffer, because the transcript shows the whole first line.
    fn skip_format_name(&mut self) {
        let mut j = self.cur_input.loc as usize;
        if self.buffer[j] != b'&' {
            return;
        }
        self.buffer[self.last as usize] = b' ';
        while self.buffer[j] != b' ' {
            j += 1;
        }
        self.cur_input.loc = j as i32;
        while self.cur_input.loc < self.cur_input.limit
            && self.buffer[self.cur_input.loc as usize] == b' '
        {
            self.cur_input.loc += 1;
        }
    }

    /// 1333
    pub fn close_files_and_terminate(&mut self) -> R {
        // 1378
        for k in 0..16 {
            self.close_write_file(k);
        }
        self.set_int_par(NEW_LINE_CHAR_CODE, -1);
        if self.tracing_stats() > 0 && self.log_opened {
            let statistics = self.job_statistics();
            self.log_file.extend_from_slice(statistics.as_bytes());
        }
        self.close_output();
        #[cfg(feature = "luatex")]
        self.lua_callback(crate::luatex::STOP_RUN)?;
        if self.log_opened {
            self.log_file.push(b'\n');
            self.selector -= 2;
            if self.selector == TERM_ONLY {
                self.print_nl("Transcript written on ");
                self.slow_print(self.log_name);
                self.print_char(i32::from(b'.'));
            }
        }
        Ok(())
    }

    /// 1334. This text bypasses the printing routines, so that `file_offset` does
    /// not change.
    fn job_statistics(&self) -> String {
        let plural = |n: i32| if n == 1 { "" } else { "s" };
        let strings = self.str_ptr - self.init_str_ptr;
        let fonts = self.font_ptr - FONT_BASE;
        let exceptions = self.hyph_exc.count;
        [
            " ".to_owned(),
            "Here is how much of TeX's memory you used:".to_owned(),
            format!(
                " {strings} string{} out of {}",
                plural(strings),
                NO_LIMIT - self.init_str_ptr
            ),
            format!(
                " {} string characters out of {}",
                self.pool_ptr - self.init_pool_ptr,
                NO_LIMIT - self.init_pool_ptr
            ),
            format!(
                " {} words of memory out of {}",
                self.lo_mem_max - MEM_BOT + self.mem_end + 1 - HI_BASE,
                MEM_END_MAX - MEM_BOT
            ),
            format!(
                " {} multiletter control sequences out of {HASH_SIZE}",
                self.cs_count
            ),
            format!(
                " {} words of font info for {fonts} font{}, out of {NO_LIMIT} for {}",
                self.fmem_ptr,
                plural(fonts),
                FONT_MAX - FONT_BASE
            ),
            format!(
                " {exceptions} hyphenation exception{} out of {HYPH_SIZE}",
                plural(exceptions)
            ),
            format!(
                " {}i,{}n,{}p,{}b,{}s stack positions out of \
                 {NO_LIMIT}i,{NO_LIMIT}n,{NO_LIMIT}p,{NO_LIMIT}b,{NO_LIMIT}s\n",
                self.max_in_stack,
                self.max_nest_stack,
                self.max_param_stack,
                self.max_buf_stack + 1,
                self.max_save_stack + 6
            ),
        ]
        .join("\n")
    }

    /// 1335
    pub fn final_cleanup(&mut self) -> R {
        let dumping = self.cur_chr == 1;
        if !dumping {
            self.set_int_par(NEW_LINE_CHAR_CODE, -1);
        }
        if self.job_name == 0 {
            self.open_log_file()?;
        }
        while !self.input_stack.is_empty() {
            if self.cur_input.state == TOKEN_LIST {
                self.end_token_list()?;
            } else {
                self.end_file_reading();
            }
        }
        while self.open_parens > 0 {
            self.print_s(" )");
            self.open_parens -= 1;
        }
        if self.cur_level > LEVEL_ONE {
            self.print_nl("(");
            self.print_esc("end occurred ");
            self.print_s("inside a group at level ");
            self.print_int(self.cur_level - LEVEL_ONE);
            self.print_char(i32::from(b')'));
            if self.config.extended {
                self.show_save_groups();
            }
        }
        while self.cond_ptr != NULL {
            self.print_nl("(");
            self.print_esc("end occurred ");
            self.print_s("when ");
            self.print_cmd_chr(IF_TEST, self.cur_if);
            if self.if_line.number != 0 {
                self.print_s(" on line ");
                self.print_line(self.if_line);
            }
            self.print_s(" was incomplete)");
            self.if_line = self.condition_line(self.cond_ptr);
            self.cur_if = self.subtype(self.cond_ptr);
            self.temp_ptr = self.cond_ptr;
            self.cond_ptr = self.link(self.cond_ptr);
            self.free_node(self.temp_ptr, IF_NODE_SIZE);
        }
        if self.history != SPOTLESS
            && (self.history == WARNING_ISSUED || self.interaction < ERROR_STOP_MODE)
            && self.selector == TERM_AND_LOG
        {
            self.selector = TERM_ONLY;
            self.print_nl("(see the transcript file for additional information)");
            self.selector = TERM_AND_LOG;
        }
        if dumping {
            if !self.config.ini {
                self.print_nl("(\\dump is performed only by INITEX)");
                return Ok(());
            }
            #[cfg(feature = "luatex")]
            {
                let errors = self.errors.len();
                self.lua_callback(crate::luatex::PRE_DUMP)?;
                // Nonstop mode can recover from a failed callback. A format
                // lacking its Lua data would be unusable on the next run.
                if self.errors.len() != errors {
                    return Ok(());
                }
            }
            self.forget_marks();
            self.flush_page_discards();
            self.flush_split_discards();
            if self.last_glue != MAX_HALFWORD {
                self.delete_glue_ref(self.last_glue);
            }
            self.dump_format()?;
        }
        Ok(())
    }
}
