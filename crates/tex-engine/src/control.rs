//! The chief executive (part 46): `main_control` takes one command after the
//! other and calls the routine for it. The loop that turns runs of letters into
//! character, ligature and kern nodes is here as well.

use crate::charcodes::{BOUNDARY_CLASS, CLASS_BASE, IGNORED_CLASS, transition_place};
use crate::constants::*;
use crate::extcodes::{INTER_CHAR_BACKUP, INTER_CHAR_TEXT, PRIMITIVE_MARK_CODE, QUIT_VMODE_CODE};
use crate::state::*;

/// Where `main_control` continues after a command.
#[derive(Clone, Copy)]
enum Next {
    /// `big_switch`: fetch the next token.
    BigSwitch,
    /// `reswitch`: the next token is in `cur_cmd` and `cur_chr` already.
    Reswitch,
    /// The job is complete.
    Exit,
}

/// The labels of the main loop (1034).
#[derive(Clone, Copy)]
enum Label {
    /// `main_loop_wrapup`
    Wrapup,
    /// `main_loop_move`
    Move,
    /// `main_loop_move+1`
    MoveItem,
    /// `main_loop_move+2`
    MoveChar,
    /// `main_loop_move_lig`
    MoveLig,
    /// `main_loop_lookahead`
    Lookahead,
    /// `main_lig_loop`
    LigLoop,
    /// `main_lig_loop+1`
    LigStep,
}

/// 1030, 1038: the commands whose `cur_chr` is a character to typeset.
#[inline(always)]
fn is_character(cmd: i32) -> bool {
    cmd == LETTER || cmd == OTHER_CHAR || cmd == CHAR_GIVEN
}

impl Engine {
    // 1030
    pub fn main_control(&mut self) -> R {
        if self.every_job() != NULL {
            self.begin_token_list(self.every_job(), EVERY_JOB_TEXT)?;
        }
        self.resume_main_control()
    }

    /// `main_control` without `\everyjob`: goes on where a run with
    /// `stop_requested` has stopped.
    pub fn resume_main_control(&mut self) -> R {
        let mut fetched = false;
        loop {
            if !fetched {
                // The output routine finishes first. It has parts of the page in local
                // registers, which makes states differ that go on in the same way.
                if self.stop_requested && !self.output_active {
                    return Ok(());
                }
                self.poll()?;
                self.get_x_token()?;
            }
            // 1031
            if self.tracing_commands() > 0 {
                self.show_cur_cmd_chr();
            }
            let next = match (self.cur_list.mode.abs(), self.cur_cmd) {
                (HMODE, LETTER | OTHER_CHAR | CHAR_GIVEN) => self.main_loop()?,
                (HMODE, CHAR_NUM) => {
                    self.scan_char_command()?;
                    self.main_loop()?
                }
                (HMODE, NO_BOUNDARY) => {
                    self.get_x_token()?;
                    if is_character(self.cur_cmd) || self.cur_cmd == CHAR_NUM {
                        self.cancel_boundary = true;
                    }
                    Next::Reswitch
                }
                (HMODE, SPACER) => {
                    if self.cur_list.space_factor == 1000 || self.adjusts_interword_glue() {
                        self.append_normal_space();
                    } else {
                        self.app_space();
                    }
                    Next::BigSwitch
                }
                (HMODE | MMODE, EX_SPACE) => {
                    self.append_normal_space();
                    Next::BigSwitch
                }
                _ => self.outer_command()?,
            };
            match next {
                Next::BigSwitch => fetched = false,
                Next::Reswitch => fetched = true,
                Next::Exit => {
                    self.stop_requested = false;
                    return Ok(());
                }
            }
        }
    }

    /// 1031: this takes the place of the interrupts of the original. The job ends
    /// when the host asks for it or when node memory is used up.
    #[inline]
    pub(crate) fn poll(&mut self) -> R {
        self.check_memory()?;
        self.poll_count = self.poll_count.wrapping_add(1);
        let interval = self.config.stop_after_commands;
        if interval > 0 && self.poll_count % interval == 0 {
            self.stop_requested = true;
        }
        if self.poll_count & 0xFF == 0
            && let Some(host) = &mut self.host.0
            && host.cancelled()
        {
            return Err(Halt::Cancelled);
        }
        Ok(())
    }

    /// 404: gets the next token that is no space, not `\relax` and not expandable.
    pub(crate) fn next_non_blank_non_relax(&mut self) -> R {
        loop {
            self.get_x_token()?;
            if self.cur_cmd != SPACER && self.cur_cmd != RELAX {
                return Ok(());
            }
        }
    }

    /// `scan_char_num; cur_chr:=cur_val`. The character keeps the origin of `\char`.
    fn scan_char_command(&mut self) -> R {
        let org = self.cur_org;
        self.scan_char_num()?;
        self.cur_chr = self.cur_val;
        self.cur_org = org;
        if self.unicode {
            // A deferred character must not scan the original number twice.
            self.cur_cmd = OTHER_CHAR;
            self.cur_cs = 0;
        }
        Ok(())
    }

    // 1034
    #[inline(always)]
    fn adjust_space_factor(&mut self) {
        let main_s = self.sf_code(self.cur_chr);
        let space_factor = &mut self.cur_list.space_factor;
        if main_s == 1000 {
            *space_factor = 1000;
        } else if main_s < 1000 {
            if main_s > 0 {
                *space_factor = main_s;
            }
        } else if *space_factor < 1000 {
            *space_factor = 1000;
        } else {
            *space_factor = main_s;
        }
    }

    /// A node for the character `cur_chr`, which was just fetched.
    #[inline(always)]
    fn new_main_char(&mut self, main_f: i32) -> Ptr {
        let p = self.get_avail();
        self.mem.set(p, Word::typed(main_f, self.cur_chr, NULL));
        self.set_origin(p, self.cur_org);
        p
    }

    /// A run starts and ends at the boundary class. Ignore transparent
    /// characters without losing the last significant class. If a list
    /// interrupts this run, finish its ligatures before executing the list.
    fn insert_between(&mut self, previous: &mut i32, character: bool) -> R<bool> {
        let left = *previous;
        let right = if character {
            let class = self.code(CLASS_BASE, self.cur_chr);
            if class == IGNORED_CLASS {
                return Ok(false);
            }
            *previous = class;
            if left == BOUNDARY_CLASS
                && self.cur_input.state == TOKEN_LIST
                && self.cur_input.index == INTER_CHAR_BACKUP
            {
                // This token already caused an insertion. Do not fire
                // the start-of-run transition a second time.
                return Ok(false);
            }
            class
        } else {
            if left == BOUNDARY_CLASS {
                return Ok(false);
            }
            BOUNDARY_CLASS
        };
        let list = self.entry(transition_place(left, right)).equiv;
        if list == NULL {
            return Ok(false);
        }
        if !character && self.tracing_commands() > 0 {
            self.show_cur_cmd_chr();
        }
        if character {
            self.cur_tok = self.packed_token();
        }
        self.back_input()?;
        if character {
            self.cur_input.index = INTER_CHAR_BACKUP;
        }
        self.begin_token_list(list, INTER_CHAR_TEXT)?;
        Ok(true)
    }

    /// 1034: appends the character `cur_chr` and those that follow.
    fn main_loop(&mut self) -> R<Next> {
        let mut class = if self.unicode && self.inter_char_token_state() > 0 {
            BOUNDARY_CLASS
        } else {
            -1
        };
        if class >= 0 && self.insert_between(&mut class, true)? {
            return Ok(Next::BigSwitch);
        }
        let mut resume = Next::Reswitch;
        self.adjust_space_factor();
        let main_f = self.cur_font();
        self.bchar = self.fnt(main_f).bchar;
        self.false_bchar = self.fnt(main_f).false_bchar;
        if self.cur_list.mode > 0 && self.language() != self.cur_list.clang {
            self.fix_language();
        }
        #[cfg(feature = "opentype")]
        if self.fnt(main_f).native.is_some() {
            return self.native_loop(main_f, class);
        }
        self.lig_stack = self.new_main_char(main_f);
        self.cur_l = self.cur_chr;
        let auto_kerns = self.has_auto_kerns();
        if auto_kerns {
            self.start_with_auto_kern(main_f, self.cur_l);
        }
        self.cur_q = self.cur_list.tail;
        let mut main_i = Word::ZERO;
        let mut main_k = if self.cancel_boundary {
            self.cancel_boundary = false;
            NON_ADDRESS
        } else {
            self.fnt(main_f).bchar_label
        };
        let mut label = if main_k == NON_ADDRESS {
            Label::MoveChar // no left boundary processing
        } else {
            self.cur_r = self.cur_l;
            self.cur_l = NON_CHAR;
            Label::LigStep // begin with the cursor after the left boundary
        };
        loop {
            label = match label {
                Label::Wrapup => {
                    self.wrapup(main_f, true, NULL);
                    Label::Move
                }
                // 1036
                Label::Move => {
                    if self.lig_stack == NULL {
                        return Ok(resume);
                    }
                    self.cur_q = self.cur_list.tail;
                    self.cur_l = self.character(self.lig_stack);
                    Label::MoveItem
                }
                Label::MoveItem => {
                    if self.is_char_node(self.lig_stack) {
                        Label::MoveChar
                    } else {
                        Label::MoveLig
                    }
                }
                Label::MoveChar => {
                    let font = self.fnt(main_f);
                    let in_range = self.cur_chr >= font.bc && self.cur_chr <= font.ec;
                    if in_range {
                        main_i = self.char_info(main_f, self.cur_l);
                    }
                    if !in_range || !self.char_exists(main_i) {
                        self.char_warning(main_f, self.cur_chr)?;
                        self.free_avail(self.lig_stack);
                        return Ok(Next::BigSwitch);
                    }
                    self.tail_append(self.lig_stack);
                    Label::Lookahead
                }
                Label::Lookahead => {
                    resume = self.look_ahead(main_f, &mut class)?;
                    Label::LigLoop
                }
                // 1039
                Label::LigLoop => {
                    if auto_kerns && self.end_with_auto_kern(main_f) {
                        Label::Move
                    } else if self.char_tag(main_i) != LIG_TAG || self.cur_r == NON_CHAR {
                        Label::Wrapup
                    } else {
                        main_k = self.lig_kern_start(main_f, main_i);
                        let main_j = self.font_info.get(main_k);
                        if main_j.b0() > STOP_FLAG {
                            main_k = self.lig_kern_restart(main_f, main_j);
                        }
                        Label::LigStep
                    }
                }
                Label::LigStep => match self.find_lig_kern(main_k) {
                    Some(main_j) => {
                        self.lig_kern_command(main_f, main_j, &mut main_i, &mut main_k)?
                    }
                    None => Label::Wrapup,
                },
                // 1037
                Label::MoveLig => {
                    let main_p = self.lig_ptr(self.lig_stack);
                    if main_p > NULL {
                        self.tail_append(main_p);
                    }
                    self.temp_ptr = self.lig_stack;
                    self.lig_stack = self.link(self.temp_ptr);
                    self.free_node(self.temp_ptr, SMALL_NODE_SIZE);
                    main_i = self.char_info(main_f, self.cur_l);
                    self.ligature_present = true;
                    if self.lig_stack != NULL {
                        self.cur_r = self.character(self.lig_stack);
                        Label::LigLoop
                    } else if main_p > NULL {
                        Label::Lookahead
                    } else {
                        self.cur_r = self.bchar;
                        Label::LigLoop
                    }
                }
            }
        }
    }

    /// Gather a native run without reducing a Unicode character to the
    /// 16-bit character field of a TFM node. The first character has
    /// already affected the space factor.
    #[cfg(feature = "opentype")]
    fn native_loop(&mut self, font: i32, mut class: i32) -> R<Next> {
        let mut resume = Next::Reswitch;
        self.cancel_boundary = false;
        let mut text = String::new();
        let mut origins = Vec::new();
        loop {
            let c = char::from_u32(self.cur_chr as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
            text.push(c);
            origins.push(self.cur_org);
            self.poll()?;
            self.get_x_token()?;
            if self.cur_cmd == CHAR_NUM {
                self.scan_char_command()?;
            }
            let character = is_character(self.cur_cmd);
            if class >= 0 && self.insert_between(&mut class, character)? {
                resume = Next::BigSwitch;
                break;
            }
            if !character {
                break;
            }
            self.adjust_space_factor();
            if origins.len() >= usize::from(u16::MAX) {
                return self.overflow("native word length", i32::from(u16::MAX));
            }
        }
        self.append_native_word(font, text, origins)?;
        Ok(resume)
    }

    /// 1035: `pack_lig`. `rt_hit` tells whether the parameter is `rt_hit` or
    /// `false`.
    fn pack_lig(&mut self, main_f: i32, rt_hit: bool) {
        let list = self.link(self.cur_q);
        let main_p = self.new_ligature(main_f, self.cur_l, list);
        // A ligature that did not consume characters gets the origin of the
        // character in front of it.
        let org = self.origin(if list > NULL { list } else { self.cur_q });
        self.set_origin(main_p, org);
        self.set_origin(self.lig_char(main_p), org);
        if self.lft_hit {
            self.set_subtype(main_p, 2);
            self.lft_hit = false;
        }
        if rt_hit && self.rt_hit && self.lig_stack == NULL {
            self.set_subtype(main_p, self.subtype(main_p) + 1);
            self.rt_hit = false;
        }
        self.set_link(self.cur_q, main_p);
        if self.has_auto_kerns() {
            let kern = self.new_auto_kern(self.auto_kern_width(main_f, NON_CHAR, self.cur_l));
            if kern != NULL {
                self.set_link(kern, main_p);
                self.set_link(self.cur_q, kern);
            }
        }
        self.cur_list.tail = main_p;
        self.ligature_present = false;
    }

    /// Handles the kern of `\pdfprependkern` and `\pdfappendkern` between `cur_l` and
    /// the next character. If there is one, it replaces the kern or the ligature of
    /// the font.
    fn end_with_auto_kern(&mut self, main_f: i32) -> bool {
        let right = if self.lig_stack == NULL {
            NON_CHAR
        } else {
            self.character(self.lig_stack)
        };
        let kern = self.new_auto_kern(self.auto_kern_width(main_f, self.cur_l, right));
        if kern != NULL {
            self.wrapup(main_f, true, kern);
        }
        kern != NULL
    }

    /// 1035: `wrapup`, with the same parameter as `pack_lig`. If `kern` is not null,
    /// it goes behind the character or ligature.
    #[inline(always)]
    fn wrapup(&mut self, main_f: i32, rt_hit: bool, kern: Ptr) {
        if self.cur_l < NON_CHAR {
            if self.link(self.cur_q) > NULL
                && self.character(self.cur_list.tail) == self.fnt(main_f).hyphen_char
            {
                self.ins_disc = true;
            }
            if self.ligature_present {
                self.pack_lig(main_f, rt_hit);
            }
            if kern != NULL {
                self.tail_append(kern);
            }
            if self.ins_disc {
                self.ins_disc = false;
                if self.cur_list.mode > 0 {
                    let p = self.new_disc();
                    self.tail_append(p);
                }
            }
        }
    }

    /// 1038: sets `lig_stack` and `cur_r` to the next character, or to null and the
    /// right boundary if another command follows.
    #[inline(always)]
    fn look_ahead(&mut self, main_f: i32, class: &mut i32) -> R<Next> {
        self.get_next()?;
        if !is_character(self.cur_cmd) {
            self.poll()?;
            self.x_token()?;
            if self.cur_cmd == CHAR_NUM {
                self.scan_char_command()?;
            } else if !is_character(self.cur_cmd) {
                if self.cur_cmd == NO_BOUNDARY {
                    self.bchar = NON_CHAR;
                }
                let inserted = *class >= 0
                    && self.cur_cmd != NO_BOUNDARY
                    && self.insert_between(class, false)?;
                self.cur_r = self.bchar;
                self.lig_stack = NULL;
                return Ok(if inserted {
                    Next::BigSwitch
                } else {
                    Next::Reswitch
                });
            }
        }
        if *class >= 0 && self.insert_between(class, true)? {
            self.cur_r = self.bchar;
            self.lig_stack = NULL;
            return Ok(Next::BigSwitch);
        }
        self.adjust_space_factor();
        self.lig_stack = self.new_main_char(main_f);
        self.cur_r = self.cur_chr;
        if self.cur_r == self.false_bchar {
            self.cur_r = NON_CHAR; // this prevents spurious ligatures
        }
        Ok(Next::Reswitch)
    }

    /// 1039: runs through the lig/kern program at `main_k` to the command for
    /// `cur_r`.
    #[inline(always)]
    fn find_lig_kern(&self, mut main_k: i32) -> Option<Word> {
        loop {
            let main_j = self.font_info.get(main_k);
            let skip = main_j.b0();
            if main_j.b1() == self.cur_r && skip <= STOP_FLAG {
                return Some(main_j);
            }
            if skip >= STOP_FLAG {
                return None;
            }
            main_k += skip + 1;
        }
    }

    /// 1040: carries out the ligature or kern command `main_j`.
    fn lig_kern_command(
        &mut self,
        main_f: i32,
        main_j: Word,
        main_i: &mut Word,
        main_k: &mut i32,
    ) -> R<Label> {
        let (op, rem) = (main_j.b2(), main_j.b3());
        if op >= KERN_FLAG {
            self.wrapup(main_f, true, NULL);
            let p = self.new_kern(self.char_kern(main_f, main_j));
            self.tail_append(p);
            return Ok(Label::Move);
        }
        if self.cur_l == NON_CHAR {
            self.lft_hit = true;
        } else if self.lig_stack == NULL {
            self.rt_hit = true;
        }
        self.poll()?; // a way out of an infinite ligature loop
        match op {
            1 | 5 => {
                self.cur_l = rem;
                *main_i = self.char_info(main_f, rem);
                self.ligature_present = true;
            }
            2 | 6 => {
                self.cur_r = rem;
                if self.lig_stack == NULL {
                    // the right boundary character is consumed
                    self.lig_stack = self.new_lig_item(rem);
                    self.bchar = NON_CHAR;
                } else if self.is_char_node(self.lig_stack) {
                    let main_p = self.lig_stack;
                    self.lig_stack = self.new_lig_item(rem);
                    self.set_lig_ptr(self.lig_stack, main_p);
                } else {
                    self.set_character(self.lig_stack, rem);
                }
            }
            3 => {
                self.cur_r = rem;
                let main_p = self.lig_stack;
                self.lig_stack = self.new_lig_item(rem);
                self.set_link(self.lig_stack, main_p);
            }
            7 | 11 => {
                self.wrapup(main_f, false, NULL);
                self.cur_q = self.cur_list.tail;
                self.cur_l = rem;
                *main_i = self.char_info(main_f, rem);
                self.ligature_present = true;
            }
            _ => {
                self.cur_l = rem;
                self.ligature_present = true;
                return Ok(if self.lig_stack == NULL {
                    Label::Wrapup
                } else {
                    Label::MoveItem
                });
            }
        }
        if op > 4 && op != 7 {
            return Ok(Label::Wrapup);
        }
        if self.cur_l < NON_CHAR {
            return Ok(Label::LigLoop);
        }
        *main_k = self.fnt(main_f).bchar_label;
        Ok(Label::LigStep)
    }

    /// 1041: `append_normal_space`. The glue gets the origin of the space.
    fn append_normal_space(&mut self) {
        self.temp_ptr = if self.space_skip() == ZERO_GLUE {
            let main_p = self.font_space_glue();
            self.new_glue(main_p)
        } else {
            self.new_param_glue(SPACE_SKIP_CODE)
        };
        self.set_origin(self.temp_ptr, self.cur_org);
        if self.adjusts_interword_glue() {
            self.adjust_interword_glue(self.temp_ptr);
        }
        self.tail_append(self.temp_ptr);
    }

    /// 1042: the glue specification for text spaces in the current font.
    fn font_space_glue(&mut self) -> Ptr {
        let f = self.cur_font();
        let mut main_p = self.fnt(f).glue;
        if main_p == NULL {
            main_p = self.new_spec(ZERO_GLUE);
            self.set_width(main_p, self.space(f));
            self.set_stretch(main_p, self.space_stretch(f));
            self.set_shrink(main_p, self.space_shrink(f));
            self.fnt_mut(f).glue = main_p;
        }
        main_p
    }

    // 1043
    pub fn app_space(&mut self) {
        let space_factor = self.cur_list.space_factor;
        let q = if space_factor >= 2000 && self.xspace_skip() != ZERO_GLUE {
            self.new_param_glue(XSPACE_SKIP_CODE)
        } else {
            let main_p = if self.space_skip() != ZERO_GLUE {
                self.space_skip()
            } else {
                self.font_space_glue()
            };
            let main_p = self.new_spec(main_p);
            // 1044
            if space_factor >= 2000 {
                let extra = self.extra_space(self.cur_font());
                self.set_width(main_p, self.width(main_p).wrapping_add(extra));
            }
            let stretch = self.xn_over_d(self.stretch(main_p), space_factor, 1000);
            self.set_stretch(main_p, stretch);
            let shrink = self.xn_over_d(self.shrink(main_p), 1000, space_factor);
            self.set_shrink(main_p, shrink);
            let q = self.new_glue(main_p);
            self.set_glue_ref_count(main_p, NULL);
            q
        };
        self.set_origin(q, self.cur_org);
        self.tail_append(q);
    }

    /// 1045: the cases of `main_control` that are not part of the inner loop.
    fn outer_command(&mut self) -> R<Next> {
        let mode = self.cur_list.mode.abs();
        match (mode, self.cur_cmd) {
            (_, RELAX) | (VMODE | MMODE, SPACER) | (MMODE, NO_BOUNDARY) => {}
            (_, IGNORE_SPACES) if self.cur_chr == PRIMITIVE_MARK_CODE => {
                if self.get_marked_primitive()? {
                    return Ok(Next::Reswitch);
                }
            }
            (_, IGNORE_SPACES) => {
                self.next_non_blank()?;
                return Ok(Next::Reswitch);
            }
            (VMODE, STOP) => {
                if self.its_all_over()? {
                    return Ok(Next::Exit);
                }
            }
            // 1048, 1098, 1111, 1144
            (VMODE, VMOVE)
            | (HMODE | MMODE, HMOVE)
            | (_, LAST_ITEM)
            | (VMODE, VADJUST)
            | (VMODE, ITAL_CORR)
            | (VMODE | HMODE, EQ_NO)
            | (_, MAC_PARAM) => self.report_illegal_case()?,
            // 1046
            (
                VMODE | HMODE,
                SUP_MARK | SUB_MARK | MATH_CHAR_NUM | MATH_GIVEN | MATH_COMP | DELIM_NUM
                | LEFT_RIGHT | ABOVE | RADICAL | MATH_STYLE | MATH_CHOICE | VCENTER | NON_SCRIPT
                | MKERN | LIMIT_SWITCH | MSKIP | MATH_ACCENT,
            )
            | (MMODE, ENDV | PAR_END | STOP | VSKIP | UN_VBOX | VALIGN | HRULE) => {
                self.insert_dollar_sign()?;
            }
            // 1056
            (VMODE, HRULE) | (HMODE | MMODE, VRULE) => {
                let p = self.scan_rule_spec()?;
                self.tail_append(p);
                if mode == VMODE {
                    self.cur_list.prev_depth = self.ignored_depth();
                } else if mode == HMODE {
                    self.cur_list.space_factor = 1000;
                }
            }
            // 1057
            (VMODE, VSKIP) | (HMODE | MMODE, HSKIP) | (MMODE, MSKIP) => self.append_glue()?,
            (_, KERN) | (MMODE, MKERN) => self.append_kern()?,
            // 1063
            (VMODE | HMODE, LEFT_BRACE) => self.new_save_level(SIMPLE_GROUP)?,
            (_, BEGIN_GROUP) => self.new_save_level(SEMI_SIMPLE_GROUP)?,
            (_, END_GROUP) => {
                if self.cur_group == SEMI_SIMPLE_GROUP {
                    self.unsave()?;
                } else {
                    self.off_save()?;
                }
            }
            // 1067
            (_, RIGHT_BRACE) => self.handle_right_brace()?,
            // 1073
            (VMODE, HMOVE) | (HMODE | MMODE, VMOVE) => {
                let t = self.cur_chr;
                self.scan_normal_dimen()?;
                if t == 0 {
                    self.scan_box(self.cur_val)?;
                } else {
                    self.scan_box(-self.cur_val)?;
                }
            }
            (_, LEADER_SHIP) => self.scan_box(LEADER_FLAG - A_LEADERS + self.cur_chr)?,
            (_, MAKE_BOX) => self.begin_box(0)?,
            // 1090
            (VMODE, START_PAR) => self.new_graf(self.cur_chr > 0)?,
            (
                VMODE,
                LETTER | OTHER_CHAR | CHAR_NUM | CHAR_GIVEN | MATH_SHIFT | UN_HBOX | VRULE | ACCENT
                | DISCRETIONARY | HSKIP | VALIGN | EX_SPACE | NO_BOUNDARY,
            ) => {
                self.back_input()?;
                self.new_graf(true)?;
            }
            // 1092
            (HMODE | MMODE, START_PAR) if self.cur_chr == QUIT_VMODE_CODE => {}
            (HMODE | MMODE, START_PAR) => self.indent_in_hmode(),
            // 1094
            (VMODE, PAR_END) => {
                self.normal_paragraph()?;
                if self.cur_list.mode > 0 {
                    self.build_page()?;
                }
            }
            (HMODE, PAR_END) => {
                if self.align_state < 0 {
                    self.off_save()?; // recover from an alignment that didn't end properly
                }
                self.end_graf()?; // back to the enclosing mode, if `mode>0`
                if self.cur_list.mode == VMODE {
                    self.build_page()?;
                }
            }
            (HMODE, STOP | VSKIP | HRULE | UN_VBOX | HALIGN) => self.head_for_vmode()?,
            // 1097
            (_, INSERT) | (HMODE | MMODE, VADJUST) => self.begin_insert_or_adjust()?,
            (_, MARK) => self.make_mark()?,
            // 1102
            (_, BREAK_PENALTY) => self.append_penalty()?,
            // 1104
            (_, REMOVE_ITEM) => self.delete_last()?,
            // 1109
            (VMODE, UN_VBOX) | (HMODE | MMODE, UN_HBOX) => self.unpackage()?,
            // 1112
            (HMODE, ITAL_CORR) => self.append_italic_correction(),
            (MMODE, ITAL_CORR) => {
                let p = self.new_kern(0);
                self.tail_append(p);
            }
            // 1116
            (HMODE | MMODE, DISCRETIONARY) => self.append_discretionary()?,
            // 1122
            (HMODE, ACCENT) => self.make_accent()?,
            // 1126
            (_, CAR_RET | TAB_MARK) => self.align_error()?,
            (_, NO_ALIGN) => self.no_align_error()?,
            (_, OMIT) => self.omit_error()?,
            // 1130
            (HMODE, VALIGN) if self.cur_chr > 0 => self.append_direction()?,
            (VMODE, HALIGN) | (HMODE, VALIGN) => self.init_align()?,
            (MMODE, HALIGN) => {
                if self.privileged()? {
                    if self.cur_group == MATH_SHIFT_GROUP {
                        self.init_align()?;
                    } else {
                        self.off_save()?;
                    }
                }
            }
            (VMODE | HMODE, ENDV) => self.do_endv()?,
            // 1134
            (_, END_CS_NAME) => self.cs_error()?,
            // 1137
            (HMODE, MATH_SHIFT) => self.init_math()?,
            // 1140
            (MMODE, EQ_NO) => {
                if self.privileged()? {
                    if self.cur_group == MATH_SHIFT_GROUP {
                        self.start_eq_no()?;
                    } else {
                        self.off_save()?;
                    }
                }
            }
            // 1150
            (MMODE, LEFT_BRACE) => {
                let p = self.new_noad();
                self.tail_append(p);
                self.back_input()?;
                self.scan_math(self.nucleus(self.cur_list.tail))?;
            }
            // 1154
            (MMODE, LETTER | OTHER_CHAR | CHAR_GIVEN) => {
                self.set_math_letter()?;
            }
            (MMODE, CHAR_NUM) => {
                self.scan_char_command()?;
                self.set_math_letter()?;
            }
            (MMODE, MATH_CHAR_NUM | MATH_GIVEN | DELIM_NUM) if self.is_umath_character() => {
                let org = self.cur_org;
                let code = self.umath_character()?;
                self.cur_org = org;
                self.append_umath_character(code);
            }
            (MMODE, MATH_CHAR_NUM) => {
                let org = self.cur_org;
                self.scan_fifteen_bit_int()?;
                self.cur_org = org;
                self.set_math_char(self.cur_val)?;
            }
            (MMODE, MATH_GIVEN) => self.set_math_char(self.cur_chr)?,
            (MMODE, DELIM_NUM) => {
                let org = self.cur_org;
                self.scan_twenty_seven_bit_int()?;
                self.cur_org = org;
                self.set_math_char(self.cur_val / 0o10000)?;
            }
            // 1158
            (MMODE, MATH_COMP) => {
                let p = self.new_noad();
                self.tail_append(p);
                self.set_type(p, self.cur_chr);
                self.scan_math(self.nucleus(p))?;
            }
            (MMODE, LIMIT_SWITCH) => self.math_limit_switch()?,
            // 1162
            (MMODE, RADICAL) => self.math_radical()?,
            // 1164
            (MMODE, ACCENT | MATH_ACCENT) => self.math_ac()?,
            // 1167
            (MMODE, VCENTER) => {
                self.scan_spec(VCENTER_GROUP, false)?;
                self.normal_paragraph()?;
                self.push_nest()?;
                self.cur_list.mode = -VMODE;
                self.cur_list.prev_depth = self.ignored_depth();
                if self.every_vbox() != NULL {
                    self.begin_token_list(self.every_vbox(), EVERY_VBOX_TEXT)?;
                }
            }
            // 1171
            (MMODE, MATH_STYLE) => {
                let p = self.new_style(self.cur_chr);
                self.tail_append(p);
            }
            (MMODE, NON_SCRIPT) => {
                let p = self.new_glue(ZERO_GLUE);
                self.tail_append(p);
                self.set_subtype(p, COND_MATH_GLUE);
            }
            (MMODE, MATH_CHOICE) => self.append_choices()?,
            // 1175
            (MMODE, SUB_MARK | SUP_MARK) => self.sub_sup()?,
            // 1180
            (MMODE, ABOVE) => self.math_fraction()?,
            // 1190
            (MMODE, LEFT_RIGHT) => self.math_left_right()?,
            // 1193
            (MMODE, MATH_SHIFT) => {
                if self.cur_group == MATH_SHIFT_GROUP {
                    self.after_math()?;
                } else {
                    self.off_save()?;
                }
            }
            // 1210
            (
                _,
                TOKS_REGISTER | ASSIGN_TOKS | ASSIGN_INT | ASSIGN_DIMEN | ASSIGN_GLUE
                | ASSIGN_MU_GLUE | ASSIGN_FONT_DIMEN | ASSIGN_FONT_INT | SET_AUX | SET_PREV_GRAF
                | SET_PAGE_DIMEN | SET_PAGE_INT | SET_BOX_DIMEN | SET_SHAPE | DEF_CODE | DEF_FAMILY
                | SET_FONT | DEF_FONT | REGISTER | ADVANCE | MULTIPLY | DIVIDE | PREFIX | LET
                | SHORTHAND_DEF | READ_TO_CS | DEF | SET_BOX | HYPH_DATA | SET_INTERACTION,
            ) => self.prefixed_command()?,
            // 1268
            (_, AFTER_ASSIGNMENT) => {
                self.get_token()?;
                self.after_token = self.cur_tok;
                self.after_token_org = self.cur_org;
            }
            // 1271
            (_, AFTER_GROUP) => {
                self.get_token()?;
                self.save_for_after(self.cur_tok)?;
            }
            // 1274
            (_, IN_STREAM) => self.open_or_close_in()?,
            // 1276
            (_, MESSAGE) => self.issue_message()?,
            // 1285
            (_, CASE_SHIFT) => self.shift_case()?,
            // 1290
            (_, XRAY) => self.show_whatever()?,
            // 1347
            (_, EXTENSION) => self.do_extension()?,
            // The original has a case for every command, so nothing is left.
            _ => return self.confusion("main_control"),
        }
        Ok(Next::BigSwitch)
    }

    // 1047
    pub fn insert_dollar_sign(&mut self) -> R {
        self.back_input()?;
        self.cur_tok = MATH_SHIFT_TOKEN + i32::from(b'$');
        self.print_err("Missing $ inserted");
        self.help(&[
            "I've inserted a begin-math/end-math symbol since I think",
            "you left one out. Proceed, with fingers crossed.",
        ]);
        self.ins_error()
    }

    // 1049
    pub fn you_cant(&mut self) {
        self.print_err("You can't use `");
        self.print_cmd_chr(self.cur_cmd, self.cur_chr);
        self.print_s("' in ");
        self.print_mode(self.cur_list.mode);
    }

    // 1050
    pub fn report_illegal_case(&mut self) -> R {
        self.you_cant();
        self.help(&[
            "Sorry, but I'm not programmed to handle this case;",
            "I'll just pretend that you didn't ask for it.",
            "If you're in the wrong mode, you might be able to",
            "return to the right one by typing `I}' or `I$' or `I\\par'.",
        ]);
        self.error()
    }

    // 1051
    pub fn privileged(&mut self) -> R<bool> {
        if self.cur_list.mode > 0 {
            return Ok(true);
        }
        self.report_illegal_case()?;
        Ok(false)
    }

    // 1054
    pub fn its_all_over(&mut self) -> R<bool> {
        if !self.privileged()? {
            return Ok(false);
        }
        if self.page_tail == PAGE_HEAD
            && self.cur_list.head == self.cur_list.tail
            && self.ship.dead_cycles == 0
        {
            return Ok(true);
        }
        self.back_input()?; // we will try to end again after ejecting residual material
        let p = self.new_null_box();
        self.tail_append(p);
        self.set_width(p, self.hsize());
        let p = self.new_glue(FILL_GLUE);
        self.tail_append(p);
        let p = self.new_penalty(-0o10000000000);
        self.tail_append(p);
        self.build_page()?;
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 1034
    #[test]
    fn the_space_factor_never_jumps_from_below_to_above_1000() {
        let mut e = Engine::blank(Config::default(), None);
        e.cur_chr = i32::from(b'x');
        let codes = [
            (1000, 999, 999),
            (999, 3000, 1000),
            (1000, 3000, 3000),
            (3000, 0, 3000),
            (3000, 1000, 1000),
        ];
        for (before, code, after) in codes {
            e.cur_list.space_factor = before;
            e.set_equiv(SF_CODE_BASE + e.cur_chr, code);
            e.adjust_space_factor();
            assert_eq!(e.cur_list.space_factor, after, "{before} and {code}");
        }
    }

    // 1039
    #[test]
    fn lig_kern_programs_skip_and_stop() {
        let mut e = Engine::blank(Config::default(), None);
        let command = |skip, next| Word::qqqq(skip, next, KERN_FLAG, 0);
        let program = [
            command(1, 65),
            command(STOP_FLAG, 66),
            command(0, 67),
            command(STOP_FLAG, 68),
        ];
        for (k, word) in program.into_iter().enumerate() {
            e.font_info.set(k as i32, word);
        }
        let mut find = |start: i32, next: i32| {
            e.cur_r = next;
            e.find_lig_kern(start).is_some()
        };
        assert!(find(0, 65) && find(0, 67) && find(0, 68) && find(1, 66));
        assert!(!find(0, 66), "the first command skips the second one");
        assert!(!find(1, 67), "the second command is the last one");
        assert!(!find(0, 69));
    }
}
