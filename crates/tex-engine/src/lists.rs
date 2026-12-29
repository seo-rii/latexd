//! Building boxes and lists (part 47): glue, kerns, groups, boxes, paragraphs,
//! insertions, marks, discretionaries and accents.

use crate::constants::*;
use crate::extcodes::*;
use crate::state::*;

/// The context codes below this one stand for `\setbox`, the codes from here to
/// `SHIP_OUT_FLAG` for `\global\setbox` (1071).
const GLOBAL_BOX_FLAG: i32 = BOX_FLAG + MAX_REGISTERS;

impl Engine {
    // 1060
    pub fn append_glue(&mut self) -> R {
        let s = self.cur_chr;
        match s {
            FIL_CODE => self.cur_val = FIL_GLUE,
            FILL_CODE => self.cur_val = FILL_GLUE,
            SS_CODE => self.cur_val = SS_GLUE,
            FIL_NEG_CODE => self.cur_val = FIL_NEG_GLUE,
            SKIP_CODE => self.scan_glue(GLUE_VAL)?,
            MSKIP_CODE => self.scan_glue(MU_VAL)?,
            _ => {}
        }
        let p = self.new_glue(self.cur_val);
        self.tail_append(p);
        if s >= SKIP_CODE {
            self.set_glue_ref_count(self.cur_val, self.glue_ref_count(self.cur_val) - 1);
            if s > SKIP_CODE {
                self.set_subtype(p, MU_GLUE);
            }
        }
        Ok(())
    }

    // 1061
    pub fn append_kern(&mut self) -> R {
        let s = self.cur_chr;
        self.scan_dimen(s == MU_GLUE, false, false)?;
        let p = self.new_kern(self.cur_val);
        self.tail_append(p);
        self.set_subtype(p, s);
        Ok(())
    }

    // 1064
    pub fn off_save(&mut self) -> R {
        if self.cur_group == BOTTOM_LEVEL {
            // 1066
            self.print_err("Extra ");
            self.print_cmd_chr(self.cur_cmd, self.cur_chr);
            self.help(&["Things are pretty mixed up, but I think the worst is over."]);
            return self.error();
        }
        self.back_input()?;
        let mut p = self.get_avail();
        self.set_link(TEMP_HEAD, p);
        self.print_err("Missing ");
        // 1065
        match self.cur_group {
            SEMI_SIMPLE_GROUP => {
                self.set_info(p, CS_TOKEN_FLAG + FROZEN_END_GROUP);
                self.print_esc("endgroup");
            }
            MATH_SHIFT_GROUP => {
                self.set_info(p, MATH_SHIFT_TOKEN + i32::from(b'$'));
                self.print_char(i32::from(b'$'));
            }
            MATH_LEFT_GROUP => {
                self.set_info(p, CS_TOKEN_FLAG + FROZEN_RIGHT);
                let q = self.get_avail();
                self.set_link(p, q);
                p = q;
                self.set_info(p, OTHER_TOKEN + i32::from(b'.'));
                self.print_esc("right.");
            }
            _ => {
                self.set_info(p, RIGHT_BRACE_TOKEN + i32::from(b'}'));
                self.print_char(i32::from(b'}'));
            }
        }
        self.print_s(" inserted");
        self.ins_list(self.link(TEMP_HEAD))?;
        self.help(&[
            "I've inserted something that you may have forgotten.",
            "(See the <inserted text> above.)",
            "With luck, this will get me unwedged. But if you",
            "really didn't forget anything, try typing `2' now; then",
            "my insertion and my current dilemma will both disappear.",
        ]);
        self.error()
    }

    // 1068
    pub fn handle_right_brace(&mut self) -> R {
        match self.cur_group {
            SIMPLE_GROUP => self.unsave(),
            BOTTOM_LEVEL => {
                self.print_err("Too many }'s");
                self.help(&[
                    "You've closed more groups than you opened.",
                    "Such booboos are generally harmless, so keep going.",
                ]);
                self.error()
            }
            SEMI_SIMPLE_GROUP | MATH_SHIFT_GROUP | MATH_LEFT_GROUP => self.extra_right_brace(),
            // 1085
            HBOX_GROUP => self.package(0),
            ADJUSTED_HBOX_GROUP => {
                self.adjust_tail = ADJUST_HEAD;
                self.package(0)
            }
            VBOX_GROUP => {
                if self.end_graf_with_token(1)? {
                    return Ok(());
                }
                self.package(0)
            }
            VTOP_GROUP => {
                if self.end_graf_with_token(1)? {
                    return Ok(());
                }
                self.package(VTOP_CODE)
            }
            // 1100
            INSERT_GROUP => self.finish_insert_or_adjust(),
            OUTPUT_GROUP => self.resume_page_builder(),
            // 1118
            DISC_GROUP => self.build_discretionary(),
            // 1132
            ALIGN_GROUP => {
                self.back_input()?;
                self.cur_tok = CS_TOKEN_FLAG + FROZEN_CR;
                self.print_err("Missing ");
                self.print_esc("cr");
                self.print_s(" inserted");
                self.help(&["I'm guessing that you meant to end an alignment here."]);
                self.ins_error()
            }
            // 1133
            NO_ALIGN_GROUP => {
                if self.end_graf_with_token(2)? {
                    return Ok(());
                }
                self.unsave()?;
                self.align_peek()
            }
            // 1168
            VCENTER_GROUP => {
                if self.end_graf_with_token(1)? {
                    return Ok(());
                }
                self.unsave()?;
                self.save_ptr -= 2;
                let p = self.vpack(self.link(self.cur_list.head), self.saved(1), self.saved(0))?;
                self.pop_nest();
                let q = self.new_noad();
                self.tail_append(q);
                self.set_type(q, VCENTER_NOAD);
                self.set_math_type(self.nucleus(q), SUB_BOX);
                self.set_info(self.nucleus(q), p);
                Ok(())
            }
            // 1173
            MATH_CHOICE_GROUP => self.build_choices(),
            // 1186
            MATH_GROUP => self.finish_math_group(),
            _ => self.confusion("rightbrace"),
        }
    }

    // 1069
    pub fn extra_right_brace(&mut self) -> R {
        self.print_err("Extra }, or forgotten ");
        match self.cur_group {
            SEMI_SIMPLE_GROUP => self.print_esc("endgroup"),
            MATH_SHIFT_GROUP => self.print_char(i32::from(b'$')),
            MATH_LEFT_GROUP => self.print_esc("right"),
            _ => {}
        }
        self.help(&[
            "I've deleted a group-closing symbol because it seems to be",
            "spurious, as in `$x}$'. But perhaps the } is legitimate and",
            "you forgot something else, as in `\\hbox{$x}'. In such cases",
            "the way to recover is to insert both the forgotten and the",
            "deleted material, e.g., by typing `I$}'.",
        ]);
        self.error()?;
        self.align_state += 1;
        Ok(())
    }

    // 1070
    pub fn normal_paragraph(&mut self) -> R {
        if self.looseness() != 0 {
            self.eq_word_define(INT_BASE + LOOSENESS_CODE, 0)?;
        }
        if self.hang_indent() != 0 {
            self.eq_word_define(DIMEN_BASE + HANG_INDENT_CODE, 0)?;
        }
        if self.hang_after() != 1 {
            self.eq_word_define(INT_BASE + HANG_AFTER_CODE, 1)?;
        }
        if self.par_shape_ptr() != NULL {
            self.eq_define(PAR_SHAPE_LOC, SHAPE_REF, NULL)?;
        }
        if self.inter_line_penalties_ptr() != NULL {
            self.eq_define(INTER_LINE_PENALTIES_LOC, SHAPE_REF, NULL)?;
        }
        Ok(())
    }

    // 1075
    pub fn box_end(&mut self, box_context: i32) -> R {
        if box_context < BOX_FLAG {
            self.append_box(box_context)
        } else if box_context < SHIP_OUT_FLAG {
            // 1077
            if box_context < GLOBAL_BOX_FLAG {
                self.eq_define(BOX_BASE - BOX_FLAG + box_context, BOX_REF, self.cur_box)
            } else {
                self.geq_define(
                    BOX_BASE - GLOBAL_BOX_FLAG + box_context,
                    BOX_REF,
                    self.cur_box,
                );
                Ok(())
            }
        } else if self.cur_box == NULL {
            Ok(())
        } else if box_context > SHIP_OUT_FLAG {
            self.append_leaders(box_context)
        } else {
            self.ship_out(self.cur_box)
        }
    }

    /// 1076: appends `cur_box` to the current list, shifted by `box_context`.
    fn append_box(&mut self, box_context: i32) -> R {
        if self.cur_box == NULL {
            return Ok(());
        }
        self.set_shift_amount(self.cur_box, box_context);
        if self.cur_list.mode.abs() == VMODE {
            self.append_to_vlist(self.cur_box);
            if self.adjust_tail != NULL {
                if self.adjust_tail != ADJUST_HEAD {
                    self.set_link(self.cur_list.tail, self.link(ADJUST_HEAD));
                    self.cur_list.tail = self.adjust_tail;
                }
                self.adjust_tail = NULL;
            }
            if self.cur_list.mode > 0 {
                self.build_page()?;
            }
        } else {
            if self.cur_list.mode.abs() == HMODE {
                self.cur_list.space_factor = 1000;
            } else {
                self.cur_box = self.new_box_noad(self.cur_box);
            }
            self.tail_append(self.cur_box);
        }
        Ok(())
    }

    /// 1076, 1093: an Ord noad whose nucleus is the box `b`.
    fn new_box_noad(&mut self, b: Ptr) -> Ptr {
        let p = self.new_noad();
        self.set_math_type(self.nucleus(p), SUB_BOX);
        self.set_info(self.nucleus(p), b);
        p
    }

    /// 1078: appends a new leader node that uses `cur_box`.
    fn append_leaders(&mut self, box_context: i32) -> R {
        self.next_non_blank_non_relax()?;
        let vertical = self.cur_list.mode.abs() == VMODE;
        if (self.cur_cmd == HSKIP && !vertical) || (self.cur_cmd == VSKIP && vertical) {
            self.append_glue()?;
            let tail = self.cur_list.tail;
            self.set_subtype(tail, box_context - (LEADER_FLAG - A_LEADERS));
            self.set_leader_ptr(tail, self.cur_box);
        } else {
            self.print_err("Leaders not followed by proper glue");
            self.help(&[
                "You should say `\\leaders <box or rule><hskip or vskip>'.",
                "I found the <box or rule>, but there's no suitable",
                "<hskip or vskip>, so I'm ignoring these leaders.",
            ]);
            self.back_error()?;
            self.flush_node_list(self.cur_box);
        }
        Ok(())
    }

    // 1079
    pub fn begin_box(&mut self, box_context: i32) -> R {
        match self.cur_chr {
            BOX_CODE => {
                self.scan_register_num()?;
                self.cur_box = self.box_(self.cur_val);
                self.set_box(self.cur_val, NULL);
            }
            COPY_CODE => {
                self.scan_register_num()?;
                self.cur_box = self.copy_node_list(self.box_(self.cur_val));
            }
            LAST_BOX_CODE => self.take_last_box()?,
            VSPLIT_CODE => {
                // 1082
                self.scan_register_num()?;
                let n = self.cur_val;
                if !self.scan_keyword("to")? {
                    self.print_err("Missing `to' inserted");
                    self.help(&[
                        "I'm working on `\\vsplit<box number> to <dimen>';",
                        "will look for the <dimen> next.",
                    ]);
                    self.error()?;
                }
                self.scan_normal_dimen()?;
                self.cur_box = self.vsplit(n, self.cur_val)?;
            }
            _ => return self.start_box(box_context),
        }
        self.box_end(box_context)
    }

    /// 1080: if the current list ends with a box node, moves it from the list to
    /// `cur_box`.
    fn take_last_box(&mut self) -> R {
        self.cur_box = NULL;
        let ListState { mode, head, .. } = self.cur_list;
        let tail = self.last_item();
        if mode.abs() == MMODE {
            self.you_cant();
            self.help(&["Sorry; this \\lastbox will be void."]);
            self.error()?;
        } else if mode == VMODE && head == tail {
            self.you_cant();
            self.help(&[
                "Sorry...I usually can't take things from the current page.",
                "This \\lastbox will therefore be void.",
            ]);
            self.error()?;
        } else if !self.is_char_node(tail)
            && matches!(self.type_(tail), HLIST_NODE | VLIST_NODE)
            && self.detach_last_item(tail)
        {
            // 1081
            self.cur_box = tail;
            self.set_shift_amount(tail, 0);
        }
        Ok(())
    }

    /// 1081, 1105: the node in front of `tail`. `None` if the last node is part of
    /// a discretionary.
    pub(crate) fn node_before(&self, tail: Ptr) -> Option<Ptr> {
        let mut q = self.cur_list.head;
        loop {
            let mut p = q;
            if !self.is_char_node(q) && self.type_(q) == DISC_NODE {
                for _ in 0..self.replace_count(q) {
                    p = self.link(p);
                }
                if p == tail {
                    return None;
                }
            }
            q = self.link(p);
            if q == tail {
                return Some(p);
            }
        }
    }

    /// 1083: starts the construction of an hbox or vbox.
    fn start_box(&mut self, box_context: i32) -> R {
        let mut k = self.cur_chr - VTOP_CODE;
        self.set_saved(0, box_context);
        if k == HMODE {
            if box_context < BOX_FLAG && self.cur_list.mode.abs() == VMODE {
                self.scan_spec(ADJUSTED_HBOX_GROUP, true)?;
            } else {
                self.scan_spec(HBOX_GROUP, true)?;
            }
        } else {
            if k == VMODE {
                self.scan_spec(VBOX_GROUP, true)?;
            } else {
                self.scan_spec(VTOP_GROUP, true)?;
                k = VMODE;
            }
            self.normal_paragraph()?;
        }
        self.push_nest()?;
        self.cur_list.mode = -k;
        if k == VMODE {
            self.cur_list.prev_depth = self.ignored_depth();
            if self.every_vbox() != NULL {
                self.begin_token_list(self.every_vbox(), EVERY_VBOX_TEXT)?;
            }
        } else {
            self.cur_list.space_factor = 1000;
            if self.every_hbox() != NULL {
                self.begin_token_list(self.every_hbox(), EVERY_HBOX_TEXT)?;
            }
        }
        Ok(())
    }

    // 1084
    pub fn scan_box(&mut self, box_context: i32) -> R {
        self.next_non_blank_non_relax()?;
        if self.cur_cmd == MAKE_BOX {
            self.begin_box(box_context)
        } else if box_context >= LEADER_FLAG && matches!(self.cur_cmd, HRULE | VRULE) {
            self.cur_box = self.scan_rule_spec()?;
            self.box_end(box_context)
        } else {
            self.print_err("A <box> was supposed to be here");
            self.help(&[
                "I was expecting to see \\hbox or \\vbox or \\copy or \\box or",
                "something like that. So you might find something missing in",
                "your output. But keep trying; you can fix this later.",
            ]);
            self.back_error()
        }
    }

    // 1086
    pub fn package(&mut self, c: i32) -> R {
        let d = self.box_max_depth();
        #[cfg(feature = "luatex")]
        let group = self.cur_group;
        self.unsave()?;
        self.save_ptr -= 3;
        let p = self.link(self.cur_list.head);
        // A filter can assign registers and reuse these save-stack slots.
        let (context, m, w) = (self.saved(0), self.saved(1), self.saved(2));
        if self.cur_list.mode == -HMODE {
            #[cfg(feature = "luatex")]
            self.lua_list_filter(p, Some((group, w, m)))?;
            self.cur_box = self.hpack(p, w, m)?;
        } else {
            self.cur_box = self.vpackage(p, w, m, d)?;
            if c == VTOP_CODE {
                // 1087
                let b = self.cur_box;
                let p = self.list_ptr(b);
                let h = if p != NULL && self.type_(p) <= RULE_NODE {
                    self.height(p)
                } else {
                    0
                };
                let depth = self.depth(b).wrapping_sub(h).wrapping_add(self.height(b));
                self.set_depth(b, depth);
                self.set_height(b, h);
            }
        }
        self.pop_nest();
        self.box_end(context)
    }

    // 1091
    pub fn norm_min(&mut self, h: i32) -> i32 {
        h.clamp(1, 63)
    }

    // 1091
    pub fn new_graf(&mut self, indented: bool) -> R {
        self.cur_list.prev_graf = 0;
        if self.cur_list.mode == VMODE || self.cur_list.head != self.cur_list.tail {
            let p = self.new_param_glue(PAR_SKIP_CODE);
            self.tail_append(p);
        }
        self.push_nest()?;
        self.cur_list.mode = HMODE;
        self.cur_list.space_factor = 1000;
        self.set_cur_lang();
        self.cur_list.clang = self.cur_lang;
        let left = self.norm_min(self.left_hyphen_min());
        let right = self.norm_min(self.right_hyphen_min());
        self.cur_list.prev_graf = (left * 0o100 + right) * 0o200000 + self.cur_lang;
        if indented {
            let p = self.indent_box();
            self.cur_list.tail = p;
            self.set_link(self.cur_list.head, p);
        }
        if self.every_par() != NULL {
            self.begin_token_list(self.every_par(), EVERY_PAR_TEXT)?;
        }
        if self.nest.len() == 1 {
            self.build_page()?; // put `par_skip` glue on the current page
        }
        Ok(())
    }

    fn indent_box(&mut self) -> Ptr {
        let p = self.new_null_box();
        self.set_width(p, self.par_indent());
        #[cfg(feature = "luatex")]
        if self.config.program == Program::LuaTex {
            self.set_subtype(p, 3); // Lua's indentation box
        }
        p
    }

    // 1093
    pub fn indent_in_hmode(&mut self) {
        if self.cur_chr > 0 {
            let mut p = self.indent_box();
            if self.cur_list.mode.abs() == HMODE {
                self.cur_list.space_factor = 1000;
            } else {
                p = self.new_box_noad(p);
            }
            self.tail_append(p);
        }
    }

    // 1095
    pub fn head_for_vmode(&mut self) -> R {
        if self.cur_list.mode < 0 {
            if self.cur_cmd != HRULE {
                return self.off_save();
            }
            self.print_err("You can't use `");
            self.print_esc("hrule");
            self.print_s("' here except with leaders");
            self.help(&[
                "To put a horizontal rule in an hbox or an alignment,",
                "you should use \\leaders or \\hrulefill (see The TeXbook).",
            ]);
            return self.error();
        }
        self.back_input()?;
        self.cur_tok = self.par_token;
        self.back_input()?;
        self.cur_input.index = INSERTED;
        Ok(())
    }

    // 1096
    pub fn end_graf(&mut self) -> R {
        if self.cur_list.mode == HMODE {
            if self.cur_list.head == self.cur_list.tail {
                // Null paragraphs are ignored.
                self.forget_segments();
                self.pop_nest();
            } else {
                self.line_break(false)?;
            }
            self.normal_paragraph()?;
            self.error_count = 0;
        }
        Ok(())
    }

    // 1099
    pub fn begin_insert_or_adjust(&mut self) -> R {
        if self.cur_cmd == VADJUST {
            self.cur_val = 255;
        } else {
            self.scan_eight_bit_int()?;
            if self.cur_val == 255 {
                self.print_err("You can't ");
                self.print_esc("insert");
                self.print_int(255);
                self.help(&["I'm changing to \\insert0; box 255 is special."]);
                self.error()?;
                self.cur_val = 0;
            }
        }
        self.set_saved(0, self.cur_val);
        self.save_ptr += 1;
        self.new_save_level(INSERT_GROUP)?;
        self.scan_left_brace()?;
        self.normal_paragraph()?;
        self.push_nest()?;
        self.cur_list.mode = -VMODE;
        self.cur_list.prev_depth = self.ignored_depth();
        Ok(())
    }

    /// 1100: the right brace of `\insert` or `\vadjust`.
    fn finish_insert_or_adjust(&mut self) -> R {
        if self.end_graf_with_token(2)? {
            return Ok(());
        }
        let q = self.split_top_skip();
        self.add_glue_ref(q);
        let d = self.split_max_depth();
        let f = self.floating_penalty();
        self.unsave()?;
        self.save_ptr -= 1;
        // `saved(0)` is the insertion number, or 255 for `\vadjust`.
        let p = self.vpack(self.link(self.cur_list.head), 0, ADDITIONAL)?;
        self.pop_nest();
        let n = self.saved(0);
        if n < 255 {
            let r = self.get_node(INS_NODE_SIZE);
            self.tail_append(r);
            self.set_type(r, INS_NODE);
            self.set_subtype(r, n);
            self.set_height(r, self.height(p).wrapping_add(self.depth(p)));
            self.set_ins_ptr(r, self.list_ptr(p));
            self.set_split_top_ptr(r, q);
            self.set_depth(r, d);
            self.set_float_cost(r, f);
        } else {
            let r = self.get_node(SMALL_NODE_SIZE);
            self.tail_append(r);
            self.set_type(r, ADJUST_NODE);
            self.set_subtype(r, 0);
            self.set_adjust_ptr(r, self.list_ptr(p));
            self.delete_glue_ref(q);
        }
        self.free_node(p, BOX_NODE_SIZE);
        if self.nest.is_empty() {
            self.build_page()?;
        }
        Ok(())
    }

    // 1101
    pub fn make_mark(&mut self) -> R {
        let mut class = 0;
        if self.cur_chr == MARKS_CODE {
            self.scan_register_num()?;
            class = self.cur_val;
        }
        self.scan_toks(false, true)?;
        let p = self.get_node(SMALL_NODE_SIZE);
        self.set_type(p, MARK_NODE);
        self.set_subtype(p, 0);
        self.set_mark_ptr(p, self.def_ref);
        self.set_mark_class(p, class);
        self.tail_append(p);
        Ok(())
    }

    // 1103
    pub fn append_penalty(&mut self) -> R {
        self.scan_int()?;
        let p = self.new_penalty(self.cur_val);
        self.tail_append(p);
        if self.cur_list.mode == VMODE {
            self.build_page()?;
        }
        Ok(())
    }

    // 1105
    pub fn delete_last(&mut self) -> R {
        let ListState { mode, head, .. } = self.cur_list;
        let tail = self.last_item();
        if mode == VMODE && tail == head {
            // 1106
            if self.cur_chr != GLUE_NODE || self.last_glue != MAX_HALFWORD {
                self.you_cant();
                let advice = match self.cur_chr {
                    KERN_NODE => "Try `I\\kern-\\lastkern' instead.",
                    GLUE_NODE => "Try `I\\vskip-\\lastskip' instead.",
                    _ => "Perhaps you can make the output routine do it.",
                };
                self.help(&[
                    "Sorry...I usually can't take things from the current page.",
                    advice,
                ]);
                self.error()?;
            }
        } else if !self.is_char_node(tail)
            && self.type_(tail) == self.cur_chr
            && self.detach_last_item(tail)
        {
            self.flush_node_list(tail);
        }
        Ok(())
    }

    // 1110
    pub fn unpackage(&mut self) -> R {
        let c = self.cur_chr;
        if c > COPY_CODE {
            let list = self.take_discards(c);
            self.append_node_list(list);
            return Ok(());
        }
        self.scan_register_num()?;
        let p = self.box_(self.cur_val);
        if p == NULL {
            return Ok(());
        }
        let compatible = match self.cur_list.mode.abs() {
            VMODE => self.type_(p) == VLIST_NODE,
            HMODE => self.type_(p) == HLIST_NODE,
            _ => false,
        };
        if !compatible {
            self.print_err("Incompatible list can't be unboxed");
            self.help(&[
                "Sorry, Pandora. (You sneaky devil.)",
                "I refuse to unbox an \\hbox in vertical mode or vice versa.",
                "And I can't open any boxes in math mode.",
            ]);
            return self.error();
        }
        let mut list = self.list_ptr(p);
        if c == COPY_CODE {
            list = self.copy_node_list(list);
        } else {
            self.set_box(self.cur_val, NULL);
            self.free_node(p, BOX_NODE_SIZE);
        }
        self.append_node_list(list);
        Ok(())
    }

    /// 1110: appends a whole list to the current one.
    fn append_node_list(&mut self, list: Ptr) {
        self.set_link(self.cur_list.tail, list);
        while self.link(self.cur_list.tail) != NULL {
            let p = self.link(self.cur_list.tail);
            if self.is_margin_kern(p) {
                self.set_link(self.cur_list.tail, self.link(p));
                self.free_node(p, SMALL_NODE_SIZE);
            } else {
                self.cur_list.tail = p;
            }
        }
    }

    // 1113
    pub fn append_italic_correction(&mut self) {
        let tail = self.cur_list.tail;
        if tail != self.cur_list.head {
            #[cfg(feature = "opentype")]
            if let Some(word) = self.native_word(tail)
                && let Some(last) = word.glyphs.last()
                && let Some(font) = &self.fnt(word.font).native
            {
                let correction = if word.text.is_empty() {
                    font.glyph_italic_correction(last.id)
                } else {
                    font.word_italic_correction(last.id)
                };
                let kern = self.new_kern(correction);
                self.tail_append(kern);
                self.set_subtype(kern, EXPLICIT);
                return;
            }
            let p = if self.is_char_node(tail) {
                tail
            } else if self.type_(tail) == LIGATURE_NODE {
                self.lig_char(tail)
            } else {
                return;
            };
            let f = self.font(p);
            let r = self.new_kern(self.char_italic(f, self.char_info(f, self.character(p))));
            self.tail_append(r);
            self.set_subtype(r, EXPLICIT);
        }
    }

    // 1117
    pub fn append_discretionary(&mut self) -> R {
        let p = self.new_disc();
        self.tail_append(p);
        if self.cur_chr == 1 {
            let f = self.cur_font();
            #[cfg(feature = "opentype")]
            if self.fnt(f).native.is_some() {
                let hyphen = self.native_hyphen(f, self.cur_org)?;
                self.set_pre_break(p, hyphen);
                return Ok(());
            }
            let c = self.fnt(f).hyphen_char;
            if (0..256).contains(&c) {
                let q = self.new_character(f, c)?;
                if q != NULL {
                    self.set_origin(q, self.cur_org);
                }
                let q = self.kern_around(f, q);
                self.set_pre_break(p, q);
            }
            Ok(())
        } else {
            self.save_ptr += 1;
            self.set_saved(-1, 0);
            self.begin_discretionary_part()
        }
    }

    /// 1117, 1119: enters the group of one of the three lists.
    fn begin_discretionary_part(&mut self) -> R {
        self.new_save_level(DISC_GROUP)?;
        self.scan_left_brace()?;
        self.push_nest()?;
        self.cur_list.mode = -HMODE;
        self.cur_list.space_factor = 1000;
        Ok(())
    }

    // 1119
    pub fn build_discretionary(&mut self) -> R {
        self.unsave()?;
        let (q, n) = self.prune_discretionary_list()?;
        let p = self.link(self.cur_list.head);
        self.pop_nest();
        match self.saved(-1) {
            0 => self.set_pre_break(self.cur_list.tail, p),
            1 => self.set_post_break(self.cur_list.tail, p),
            2 => return self.finish_discretionary(p, q, n),
            _ => {}
        }
        self.set_saved(-1, self.saved(-1) + 1);
        self.begin_discretionary_part()
    }

    /// 1120: attaches the third list, which has `n` nodes from `p` to `q`, to the
    /// current list.
    fn finish_discretionary(&mut self, p: Ptr, q: Ptr, mut n: i32) -> R {
        let tail = self.cur_list.tail;
        if n > 0 && self.cur_list.mode.abs() == MMODE {
            self.print_err("Illegal math ");
            self.print_esc("discretionary");
            self.help(&[
                "Sorry: The third part of a discretionary break must be",
                "empty, in math formulas. I had to delete your third part.",
            ]);
            self.flush_node_list(p);
            n = 0;
            self.error()?;
        } else {
            self.set_link(tail, p);
        }
        if n <= MAX_QUARTERWORD {
            self.set_replace_count(tail, n);
        } else {
            self.print_err("Discretionary list is too long");
            self.help(&[
                "Wow---I never thought anybody would tweak me here.",
                "You can't seriously need such a huge discretionary list?",
            ]);
            self.error()?;
        }
        if n > 0 {
            #[cfg(feature = "opentype")]
            self.end_native_replacement(q);
            self.cur_list.tail = q;
        }
        self.save_ptr -= 1;
        Ok(())
    }

    /// 1121: cuts the current list in front of the first node that may not occur in
    /// a discretionary. Returns the last node and the length of the list.
    fn prune_discretionary_list(&mut self) -> R<(Ptr, i32)> {
        let mut q = self.cur_list.head;
        let mut p = self.link(q);
        let mut n = 0;
        while p != NULL {
            #[cfg(feature = "opentype")]
            if self.native_word(p).is_some_and(|word| !word.is_math) {
                q = p;
                p = self.link(q);
                n += 1;
                continue;
            }
            if !self.is_char_node(p)
                && self.type_(p) > RULE_NODE
                && self.type_(p) != KERN_NODE
                && self.type_(p) != LIGATURE_NODE
            {
                self.print_err("Improper discretionary list");
                self.help(&["Discretionary lists must contain only boxes and kerns."]);
                self.error()?;
                self.begin_diagnostic();
                self.print_nl("The following discretionary sublist has been deleted:");
                self.show_box(p);
                self.end_diagnostic(true);
                self.flush_node_list(p);
                self.set_link(q, NULL);
                break;
            }
            q = p;
            p = self.link(q);
            n += 1;
        }
        Ok((q, n))
    }

    // 1123
    pub fn make_accent(&mut self) -> R {
        let org = self.cur_org;
        self.scan_char_num()?;
        let mut f = self.cur_font();
        let mut p = self.new_character(f, self.cur_val)?;
        if p != NULL {
            self.set_origin(p, org);
            let x = self.x_height(f);
            let s = f64::from(self.slant(f)) / 65536.0;
            let a = self.char_width(f, self.char_info(f, self.character(p)));
            self.do_assignments()?;
            // 1124
            let mut q = NULL;
            f = self.cur_font();
            let org = self.cur_org;
            if matches!(self.cur_cmd, LETTER | OTHER_CHAR | CHAR_GIVEN) {
                q = self.new_character(f, self.cur_chr)?;
            } else if self.cur_cmd == CHAR_NUM {
                self.scan_char_num()?;
                q = self.new_character(f, self.cur_val)?;
            } else {
                self.back_input()?;
            }
            if q != NULL {
                self.set_origin(q, org);
                // 1125
                let t = f64::from(self.slant(f)) / 65536.0;
                let i = self.char_info(f, self.character(q));
                let w = self.char_width(f, i);
                let h = self.char_height(f, self.height_depth(i));
                if h != x {
                    // the accent must be shifted up or down
                    p = self.hpack_natural(p)?;
                    self.set_shift_amount(p, x.wrapping_sub(h));
                }
                let delta = (f64::from(w.wrapping_sub(a)) / 2.0 + f64::from(h) * t
                    - f64::from(x) * s)
                    .round() as i32;
                let r = self.new_kern(delta);
                self.set_subtype(r, ACC_KERN);
                self.set_link(self.cur_list.tail, r);
                self.set_link(r, p);
                let r = self.new_kern(a.wrapping_neg().wrapping_sub(delta));
                self.set_subtype(r, ACC_KERN);
                self.cur_list.tail = r;
                self.set_link(p, r);
                p = q;
            }
            self.tail_append(p);
            self.cur_list.space_factor = 1000;
        }
        Ok(())
    }

    // 1127
    pub fn align_error(&mut self) -> R {
        if self.align_state.abs() > 2 {
            // 1128
            self.print_err("Misplaced ");
            self.print_cmd_chr(self.cur_cmd, self.cur_chr);
            if self.cur_tok == TAB_TOKEN + i32::from(b'&') {
                self.help(&[
                    "I can't figure out why you would want to use a tab mark",
                    "here. If you just want an ampersand, the remedy is",
                    "simple: Just type `I\\&' now. But if some right brace",
                    "up above has ended a previous alignment prematurely,",
                    "you're probably due for more error messages, and you",
                    "might try typing `S' now just to see what is salvageable.",
                ]);
            } else {
                self.help(&[
                    "I can't figure out why you would want to use a tab mark",
                    "or \\cr or \\span just now. If something like a right brace",
                    "up above has ended a previous alignment prematurely,",
                    "you're probably due for more error messages, and you",
                    "might try typing `S' now just to see what is salvageable.",
                ]);
            }
            return self.error();
        }
        self.back_input()?;
        if self.align_state < 0 {
            self.print_err("Missing { inserted");
            self.align_state += 1;
            self.cur_tok = LEFT_BRACE_TOKEN + i32::from(b'{');
        } else {
            self.print_err("Missing } inserted");
            self.align_state -= 1;
            self.cur_tok = RIGHT_BRACE_TOKEN + i32::from(b'}');
        }
        self.help(&[
            "I've put in what seems to be necessary to fix",
            "the current column of the current alignment.",
            "Try to go on, since this might almost work.",
        ]);
        self.ins_error()
    }

    // 1129
    pub fn no_align_error(&mut self) -> R {
        self.print_err("Misplaced ");
        self.print_esc("noalign");
        self.help(&[
            "I expect to see \\noalign only after the \\cr of",
            "an alignment. Proceed, and I'll ignore this case.",
        ]);
        self.error()
    }

    // 1129
    pub fn omit_error(&mut self) -> R {
        self.print_err("Misplaced ");
        self.print_esc("omit");
        self.help(&[
            "I expect to see \\omit only after tab marks or the \\cr of",
            "an alignment. Proceed, and I'll ignore this case.",
        ]);
        self.error()
    }

    // 1131
    pub fn do_endv(&mut self) -> R {
        let mut level = self.cur_input;
        let mut base_ptr = self.input_stack.len();
        while level.index != V_TEMPLATE
            && level.loc == NULL
            && level.state == TOKEN_LIST
            && base_ptr > 0
        {
            base_ptr -= 1;
            level = self.input_stack[base_ptr];
        }
        self.base_ptr = base_ptr as i32;
        if level.index != V_TEMPLATE || level.loc != NULL || level.state != TOKEN_LIST {
            return self.fatal_error("(interwoven alignment preambles are not allowed)");
        }
        if self.cur_group == ALIGN_GROUP {
            if self.end_graf_with_token(2)? {
                return Ok(());
            }
            if self.fin_col()? {
                self.fin_row()?;
            }
            Ok(())
        } else {
            self.off_save()
        }
    }

    // 1135
    pub fn cs_error(&mut self) -> R {
        self.print_err("Extra ");
        self.print_esc("endcsname");
        self.help(&["I'm ignoring this, since I wasn't doing a \\csname."]);
        self.error()
    }

    /// 1186: the right brace of a subformula. Braces around a single character or
    /// accent have no effect.
    fn finish_math_group(&mut self) -> R {
        self.unsave()?;
        self.save_ptr -= 1;
        let field = self.saved(0);
        self.set_math_type(field, SUB_MLIST);
        let p = self.fin_mlist(NULL)?;
        self.set_info(field, p);
        if p == NULL || self.link(p) != NULL {
            return Ok(());
        }
        if self.type_(p) == ORD_NOAD {
            if self.math_type(self.subscr(p)) == EMPTY && self.math_type(self.supscr(p)) == EMPTY {
                self.copy_word(field, self.nucleus(p));
                self.free_node(p, NOAD_SIZE);
            }
        } else if self.type_(p) == ACCENT_NOAD {
            let tail = self.cur_list.tail;
            if field == self.nucleus(tail) && self.type_(tail) == ORD_NOAD {
                // 1187
                let mut q = self.cur_list.head;
                while self.link(q) != tail {
                    q = self.link(q);
                }
                self.set_link(q, p);
                self.free_node(tail, NOAD_SIZE);
                self.cur_list.tail = p;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 1081, 1105
    #[test]
    fn the_last_node_can_belong_to_a_discretionary() {
        let mut e = Engine::blank(Config::default(), None);
        let (head, disc, kern, last) = (HI_BASE + 1, 100, 110, 120);
        e.set_link(head, disc);
        e.set_type(disc, DISC_NODE);
        e.set_link(disc, kern);
        e.set_type(kern, KERN_NODE);
        e.set_link(kern, last);
        e.set_type(last, KERN_NODE);
        e.cur_list.head = head;
        e.cur_list.tail = last;

        for (replaced, before) in [(0, Some(kern)), (1, Some(kern)), (2, None)] {
            e.set_replace_count(disc, replaced);
            assert_eq!(
                e.node_before(e.cur_list.tail),
                before,
                "{replaced} nodes replaced"
            );
        }
        e.cur_list.tail = disc;
        assert_eq!(e.node_before(e.cur_list.tail), Some(head));
    }

    // 1091
    #[test]
    fn hyphenation_minimums_fit_into_six_bits() {
        let mut e = Engine::blank(Config::default(), None);
        let values = [-5, 0, 1, 2, 63, 64, i32::MAX].map(|h| e.norm_min(h));
        assert_eq!(values, [1, 1, 1, 2, 63, 63, 63]);
    }
}
