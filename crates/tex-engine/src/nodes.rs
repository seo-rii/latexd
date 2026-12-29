//! Access to node fields, equivalents, font data and registers.
//!
//! These are the macros of "TeX: The Program" as methods. A getter has the name
//! of the macro, the matching setter starts with `set_`. `type` is spelled
//! `type_` and `box` is spelled `box_`, because both are Rust keywords.
#![allow(dead_code)]

use std::sync::Arc;

use crate::charcodes::code_place;
use crate::constants::*;
use crate::encoding::{decode, encode};
use crate::state::*;

impl Engine {
    // --- raw words ---------------------------------------------------------

    /// 118
    #[inline(always)]
    pub fn link(&self, p: Ptr) -> i32 {
        self.mem.get(p).rh()
    }

    #[inline(always)]
    pub fn set_link(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_rh(value));
    }

    #[inline(always)]
    pub fn info(&self, p: Ptr) -> i32 {
        self.mem.get(p).lh()
    }

    #[inline(always)]
    pub fn set_info(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_lh(value));
    }

    /// 133
    #[inline(always)]
    pub fn type_(&self, p: Ptr) -> i32 {
        self.mem.get(p).b0()
    }

    #[inline(always)]
    pub fn set_type(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b0(value));
    }

    #[inline(always)]
    pub fn subtype(&self, p: Ptr) -> i32 {
        self.mem.get(p).b1()
    }

    #[inline(always)]
    pub fn set_subtype(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b1(value));
    }

    /// `mem[p].sc` or `mem[p].int`.
    #[inline(always)]
    pub fn mem_sc(&self, p: Ptr) -> i32 {
        self.mem.get(p).int()
    }

    #[inline(always)]
    pub fn set_mem_sc(&mut self, p: Ptr, value: i32) {
        self.mem.set(p, Word::of_int(value));
    }

    /// `mem[p] := mem[q]`, together with the source origin.
    #[inline(always)]
    pub fn copy_word(&mut self, p: Ptr, q: Ptr) {
        self.mem.set(p, self.mem.get(q));
        self.org.set(p, self.org.get(q));
    }

    /// Source origin of the node, character or token at `p`.
    #[inline(always)]
    pub fn origin(&self, p: Ptr) -> u32 {
        self.org.get(p)
    }

    #[inline(always)]
    pub fn set_origin(&mut self, p: Ptr, origin: u32) {
        self.org.set(p, origin);
    }

    /// 134
    #[inline(always)]
    pub fn is_char_node(&self, p: Ptr) -> bool {
        p >= HI_BASE
    }

    /// `empty_flag` in the link field marks an empty variable-size node (124).
    #[inline(always)]
    pub fn is_empty_node(&self, p: Ptr) -> bool {
        self.link(p) == EMPTY_FLAG
    }

    // --- node fields ---------------------------------------------------------

    /// 134
    #[inline(always)]
    pub fn font(&self, p: Ptr) -> i32 {
        self.mem.get(p).b0()
    }

    #[inline(always)]
    pub fn set_font(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b0(value));
    }

    #[inline(always)]
    pub fn character(&self, p: Ptr) -> i32 {
        self.mem.get(p).b1()
    }

    #[inline(always)]
    pub fn set_character(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b1(value));
    }

    /// 124: also `pre_break`, `glue_ptr`
    #[inline(always)]
    pub fn llink(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).lh()
    }

    #[inline(always)]
    pub fn set_llink(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_lh(value));
    }

    /// 124: also `post_break`, `leader_ptr`
    #[inline(always)]
    pub fn rlink(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_rlink(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    /// 135
    #[inline(always)]
    pub fn width(&self, p: Ptr) -> i32 {
        self.mem.get(p + WIDTH_OFFSET).int()
    }

    #[inline(always)]
    pub fn set_width(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + WIDTH_OFFSET, Word::of_int(value));
    }

    #[inline(always)]
    pub fn depth(&self, p: Ptr) -> i32 {
        self.mem.get(p + DEPTH_OFFSET).int()
    }

    #[inline(always)]
    pub fn set_depth(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + DEPTH_OFFSET, Word::of_int(value));
    }

    #[inline(always)]
    pub fn height(&self, p: Ptr) -> i32 {
        self.mem.get(p + HEIGHT_OFFSET).int()
    }

    #[inline(always)]
    pub fn set_height(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + HEIGHT_OFFSET, Word::of_int(value));
    }

    #[inline(always)]
    pub fn shift_amount(&self, p: Ptr) -> i32 {
        self.mem.get(p + 4).int()
    }

    #[inline(always)]
    pub fn set_shift_amount(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 4, Word::of_int(value));
    }

    #[inline(always)]
    pub fn list_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + LIST_OFFSET).rh()
    }

    #[inline(always)]
    pub fn set_list_ptr(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + LIST_OFFSET);
        self.mem.set(p + LIST_OFFSET, word.with_rh(value));
    }

    #[inline(always)]
    pub fn glue_order(&self, p: Ptr) -> i32 {
        self.mem.get(p + LIST_OFFSET).b1()
    }

    #[inline(always)]
    pub fn set_glue_order(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + LIST_OFFSET);
        self.mem.set(p + LIST_OFFSET, word.with_b1(value));
    }

    #[inline(always)]
    pub fn glue_sign(&self, p: Ptr) -> i32 {
        self.mem.get(p + LIST_OFFSET).b0()
    }

    #[inline(always)]
    pub fn set_glue_sign(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + LIST_OFFSET);
        self.mem.set(p + LIST_OFFSET, word.with_b0(value));
    }

    #[inline(always)]
    pub fn glue_set(&self, p: Ptr) -> f64 {
        self.mem.get(p + GLUE_OFFSET).gr()
    }

    #[inline(always)]
    pub fn set_glue_set(&mut self, p: Ptr, value: f64) {
        self.mem.set(p + GLUE_OFFSET, Word::of_gr(value));
    }

    /// 140
    #[inline(always)]
    pub fn float_cost(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).int()
    }

    #[inline(always)]
    pub fn set_float_cost(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 1, Word::of_int(value));
    }

    #[inline(always)]
    pub fn ins_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + 4).lh()
    }

    #[inline(always)]
    pub fn set_ins_ptr(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 4);
        self.mem.set(p + 4, word.with_lh(value));
    }

    #[inline(always)]
    pub fn split_top_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + 4).rh()
    }

    #[inline(always)]
    pub fn set_split_top_ptr(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 4);
        self.mem.set(p + 4, word.with_rh(value));
    }

    /// 141
    #[inline(always)]
    pub fn mark_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).int()
    }

    #[inline(always)]
    pub fn set_mark_ptr(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 1, Word::of_int(value));
    }

    /// Mark class of a mark node (e-TeX), in the unused half of its second word.
    #[inline(always)]
    pub fn mark_class(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_mark_class(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    /// 142
    #[inline(always)]
    pub fn adjust_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).lh()
    }

    #[inline(always)]
    pub fn set_adjust_ptr(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_lh(value));
    }

    /// 1 for `\vadjust pre`.
    #[inline(always)]
    pub fn adjust_pre(&self, p: Ptr) -> i32 {
        self.mem.get(p).b1()
    }

    #[inline(always)]
    pub fn set_adjust_pre(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b1(value));
    }

    /// 143
    #[inline(always)]
    pub fn lig_char(&self, p: Ptr) -> Ptr {
        p + 1
    }

    #[inline(always)]
    pub fn lig_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_lig_ptr(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    /// 145
    #[inline(always)]
    pub fn replace_count(&self, p: Ptr) -> i32 {
        self.mem.get(p).b1()
    }

    #[inline(always)]
    pub fn set_replace_count(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b1(value));
    }

    #[inline(always)]
    pub fn pre_break(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).lh()
    }

    #[inline(always)]
    pub fn set_pre_break(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_lh(value));
    }

    #[inline(always)]
    pub fn post_break(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_post_break(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    /// 149
    #[inline(always)]
    pub fn glue_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).lh()
    }

    #[inline(always)]
    pub fn set_glue_ptr(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_lh(value));
    }

    #[inline(always)]
    pub fn leader_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_leader_ptr(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    /// 150
    #[inline(always)]
    pub fn glue_ref_count(&self, p: Ptr) -> i32 {
        self.mem.get(p).rh()
    }

    #[inline(always)]
    pub fn set_glue_ref_count(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_rh(value));
    }

    #[inline(always)]
    pub fn stretch(&self, p: Ptr) -> i32 {
        self.mem.get(p + 2).int()
    }

    #[inline(always)]
    pub fn set_stretch(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 2, Word::of_int(value));
    }

    #[inline(always)]
    pub fn shrink(&self, p: Ptr) -> i32 {
        self.mem.get(p + 3).int()
    }

    #[inline(always)]
    pub fn set_shrink(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 3, Word::of_int(value));
    }

    #[inline(always)]
    pub fn stretch_order(&self, p: Ptr) -> i32 {
        self.mem.get(p).b0()
    }

    #[inline(always)]
    pub fn set_stretch_order(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b0(value));
    }

    #[inline(always)]
    pub fn shrink_order(&self, p: Ptr) -> i32 {
        self.mem.get(p).b1()
    }

    #[inline(always)]
    pub fn set_shrink_order(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b1(value));
    }

    /// 157
    #[inline(always)]
    pub fn penalty(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).int()
    }

    #[inline(always)]
    pub fn set_penalty(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 1, Word::of_int(value));
    }

    /// 159
    #[inline(always)]
    pub fn glue_stretch(&self, p: Ptr) -> i32 {
        self.mem.get(p + GLUE_OFFSET).int()
    }

    #[inline(always)]
    pub fn set_glue_stretch(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + GLUE_OFFSET, Word::of_int(value));
    }

    #[inline(always)]
    pub fn glue_shrink(&self, p: Ptr) -> i32 {
        self.mem.get(p + 4).int()
    }

    #[inline(always)]
    pub fn set_glue_shrink(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 4, Word::of_int(value));
    }

    #[inline(always)]
    pub fn span_count(&self, p: Ptr) -> i32 {
        self.mem.get(p).b1()
    }

    #[inline(always)]
    pub fn set_span_count(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b1(value));
    }

    /// 200
    #[inline(always)]
    pub fn token_ref_count(&self, p: Ptr) -> i32 {
        self.mem.get(p).lh()
    }

    #[inline(always)]
    pub fn set_token_ref_count(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_lh(value));
    }

    /// 148: true if a node of this type precedes a legal breakpoint at glue.
    #[inline(always)]
    pub fn precedes_break(&self, p: Ptr) -> bool {
        self.type_(p) < MATH_NODE
    }

    #[inline(always)]
    pub fn non_discardable(&self, p: Ptr) -> bool {
        self.type_(p) < MATH_NODE
    }

    /// 203
    #[inline(always)]
    pub fn add_token_ref(&mut self, p: Ptr) {
        self.set_token_ref_count(p, self.token_ref_count(p) + 1);
    }

    #[inline(always)]
    pub fn add_glue_ref(&mut self, p: Ptr) {
        self.set_glue_ref_count(p, self.glue_ref_count(p) + 1);
    }

    // --- math nodes (681 to 689) ---------------------------------------------

    #[inline(always)]
    pub fn nucleus(&self, p: Ptr) -> Ptr {
        p + 1
    }

    #[inline(always)]
    pub fn supscr(&self, p: Ptr) -> Ptr {
        p + 2
    }

    #[inline(always)]
    pub fn subscr(&self, p: Ptr) -> Ptr {
        p + 3
    }

    #[inline(always)]
    pub fn left_delimiter(&self, p: Ptr) -> Ptr {
        p + 4
    }

    #[inline(always)]
    pub fn right_delimiter(&self, p: Ptr) -> Ptr {
        p + 5
    }

    #[inline(always)]
    pub fn accent_chr(&self, p: Ptr) -> Ptr {
        p + 4
    }

    #[inline(always)]
    pub fn numerator(&self, p: Ptr) -> Ptr {
        p + 2
    }

    #[inline(always)]
    pub fn denominator(&self, p: Ptr) -> Ptr {
        p + 3
    }

    #[inline(always)]
    pub fn scripts_allowed(&self, p: Ptr) -> bool {
        self.type_(p) >= ORD_NOAD && self.type_(p) < LEFT_NOAD
    }

    #[inline(always)]
    pub fn math_type(&self, p: Ptr) -> i32 {
        self.mem.get(p).rh()
    }

    #[inline(always)]
    pub fn set_math_type(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_rh(value));
    }

    #[inline(always)]
    pub fn fam(&self, p: Ptr) -> i32 {
        self.mem.get(p).b0()
    }

    #[inline(always)]
    pub fn set_fam(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b0(value));
    }

    #[inline(always)]
    pub fn thickness(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).int()
    }

    #[inline(always)]
    pub fn set_thickness(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 1, Word::of_int(value));
    }

    #[inline(always)]
    pub fn small_fam(&self, p: Ptr) -> i32 {
        self.mem.get(p).b0()
    }

    #[inline(always)]
    pub fn set_small_fam(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b0(value));
    }

    #[inline(always)]
    pub fn small_char(&self, p: Ptr) -> i32 {
        self.mem.get(p).b1()
    }

    #[inline(always)]
    pub fn set_small_char(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b1(value));
    }

    #[inline(always)]
    pub fn large_fam(&self, p: Ptr) -> i32 {
        self.mem.get(p).b2()
    }

    #[inline(always)]
    pub fn set_large_fam(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(
            p,
            Word((word.0 & !0xFFFF_0000_0000) | ((value as u16 as u64) << 32)),
        );
    }

    #[inline(always)]
    pub fn large_char(&self, p: Ptr) -> i32 {
        self.mem.get(p).b3()
    }

    #[inline(always)]
    pub fn set_large_char(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(
            p,
            Word((word.0 & !0xFFFF_0000_0000_0000) | ((value as u16 as u64) << 48)),
        );
    }

    #[inline(always)]
    pub fn display_mlist(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).lh()
    }

    #[inline(always)]
    pub fn set_display_mlist(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_lh(value));
    }

    #[inline(always)]
    pub fn text_mlist(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_text_mlist(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    #[inline(always)]
    pub fn script_mlist(&self, p: Ptr) -> i32 {
        self.mem.get(p + 2).lh()
    }

    #[inline(always)]
    pub fn set_script_mlist(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 2);
        self.mem.set(p + 2, word.with_lh(value));
    }

    #[inline(always)]
    pub fn script_script_mlist(&self, p: Ptr) -> i32 {
        self.mem.get(p + 2).rh()
    }

    #[inline(always)]
    pub fn set_script_script_mlist(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 2);
        self.mem.set(p + 2, word.with_rh(value));
    }

    // --- alignment, line and page breaking (769, 819, 821, 981) ----------------

    #[inline(always)]
    pub fn u_part(&self, p: Ptr) -> i32 {
        self.mem.get(p + 3).int()
    }

    #[inline(always)]
    pub fn set_u_part(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 3, Word::of_int(value));
    }

    #[inline(always)]
    pub fn v_part(&self, p: Ptr) -> i32 {
        self.mem.get(p + 2).int()
    }

    #[inline(always)]
    pub fn set_v_part(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 2, Word::of_int(value));
    }

    #[inline(always)]
    pub fn extra_info(&self, p: Ptr) -> i32 {
        self.mem.get(p + 5).lh()
    }

    #[inline(always)]
    pub fn set_extra_info(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 5);
        self.mem.set(p + 5, word.with_lh(value));
    }

    #[inline(always)]
    pub fn fitness(&self, p: Ptr) -> i32 {
        self.mem.get(p).b1()
    }

    #[inline(always)]
    pub fn set_fitness(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_b1(value));
    }

    #[inline(always)]
    pub fn break_node(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_break_node(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    #[inline(always)]
    pub fn line_number(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).lh()
    }

    #[inline(always)]
    pub fn set_line_number(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_lh(value));
    }

    #[inline(always)]
    pub fn total_demerits(&self, p: Ptr) -> i32 {
        self.mem.get(p + 2).int()
    }

    #[inline(always)]
    pub fn set_total_demerits(&mut self, p: Ptr, value: i32) {
        self.mem.set(p + 2, Word::of_int(value));
    }

    #[inline(always)]
    pub fn cur_break(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_cur_break(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    #[inline(always)]
    pub fn prev_break(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).lh()
    }

    #[inline(always)]
    pub fn set_prev_break(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_lh(value));
    }

    #[inline(always)]
    pub fn serial(&self, p: Ptr) -> i32 {
        self.mem.get(p).lh()
    }

    #[inline(always)]
    pub fn set_serial(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p);
        self.mem.set(p, word.with_lh(value));
    }

    #[inline(always)]
    pub fn broken_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_broken_ptr(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    #[inline(always)]
    pub fn broken_ins(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).lh()
    }

    #[inline(always)]
    pub fn set_broken_ins(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_lh(value));
    }

    #[inline(always)]
    pub fn last_ins_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + 2).rh()
    }

    #[inline(always)]
    pub fn set_last_ins_ptr(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 2);
        self.mem.set(p + 2, word.with_rh(value));
    }

    #[inline(always)]
    pub fn best_ins_ptr(&self, p: Ptr) -> i32 {
        self.mem.get(p + 2).lh()
    }

    #[inline(always)]
    pub fn set_best_ins_ptr(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 2);
        self.mem.set(p + 2, word.with_lh(value));
    }

    // --- whatsits (1341) -------------------------------------------------------

    #[inline(always)]
    pub fn what_lang(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_what_lang(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    #[inline(always)]
    pub fn what_lhm(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).b0()
    }

    #[inline(always)]
    pub fn set_what_lhm(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_b0(value));
    }

    #[inline(always)]
    pub fn what_rhm(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).b1()
    }

    #[inline(always)]
    pub fn set_what_rhm(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_b1(value));
    }

    #[inline(always)]
    pub fn write_tokens(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_write_tokens(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    #[inline(always)]
    pub fn write_stream(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).lh()
    }

    #[inline(always)]
    pub fn set_write_stream(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_lh(value));
    }

    #[inline(always)]
    pub fn open_name(&self, p: Ptr) -> i32 {
        self.mem.get(p + 1).rh()
    }

    #[inline(always)]
    pub fn set_open_name(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 1);
        self.mem.set(p + 1, word.with_rh(value));
    }

    #[inline(always)]
    pub fn open_area(&self, p: Ptr) -> i32 {
        self.mem.get(p + 2).lh()
    }

    #[inline(always)]
    pub fn set_open_area(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 2);
        self.mem.set(p + 2, word.with_lh(value));
    }

    #[inline(always)]
    pub fn open_ext(&self, p: Ptr) -> i32 {
        self.mem.get(p + 2).rh()
    }

    #[inline(always)]
    pub fn set_open_ext(&mut self, p: Ptr, value: i32) {
        let word = self.mem.get(p + 2);
        self.mem.set(p + 2, word.with_rh(value));
    }

    // --- the current list (213, 214) -----------------------------------------

    /// `link(tail):=p; tail:=link(tail)`
    #[inline(always)]
    pub fn tail_append(&mut self, p: Ptr) {
        self.set_link(self.cur_list.tail, p);
        self.cur_list.tail = p;
    }

    // --- equivalents (221 to 247) --------------------------------------------

    #[inline(always)]
    pub fn eq_type(&self, p: Ptr) -> i32 {
        i32::from(self.eqtb.get(p).kind)
    }

    #[inline(always)]
    pub fn eq_level(&self, p: Ptr) -> i32 {
        i32::from(self.eqtb.get(p).level)
    }

    /// `equiv(p)`, or `eqtb[p].int` and `eqtb[p].sc`.
    #[inline(always)]
    pub fn equiv(&self, p: Ptr) -> i32 {
        self.eqtb.get(p).equiv
    }

    #[inline(always)]
    pub fn set_eq_type(&mut self, p: Ptr, value: i32) {
        let entry = self.eqtb.get(p);
        self.eqtb.set(
            p,
            EqEntry {
                kind: value as u16,
                ..entry
            },
        );
    }

    #[inline(always)]
    pub fn set_eq_level(&mut self, p: Ptr, value: i32) {
        let entry = self.eqtb.get(p);
        self.eqtb.set(
            p,
            EqEntry {
                level: value as u16,
                ..entry
            },
        );
    }

    /// Changes the value only; no grouping, no reference counts.
    #[inline(always)]
    pub fn set_equiv(&mut self, p: Ptr, value: i32) {
        let entry = self.eqtb.get(p);
        self.eqtb.set(
            p,
            EqEntry {
                equiv: value,
                ..entry
            },
        );
    }

    #[inline(always)]
    pub fn skip(&self, n: i32) -> i32 {
        self.equiv(SKIP_BASE + n)
    }

    #[inline(always)]
    pub fn mu_skip(&self, n: i32) -> i32 {
        self.equiv(MU_SKIP_BASE + n)
    }

    #[inline(always)]
    pub fn glue_par(&self, n: i32) -> i32 {
        self.equiv(GLUE_BASE + n)
    }

    #[inline(always)]
    pub fn toks(&self, n: i32) -> i32 {
        self.equiv(TOKS_BASE + n)
    }

    #[inline(always)]
    pub fn box_(&self, n: i32) -> i32 {
        self.equiv(BOX_BASE + n)
    }

    #[inline(always)]
    pub fn family_font(&self, family: i32, size: i32) -> i32 {
        self.entry(crate::charcodes::family_place(size, family))
            .equiv
    }

    #[inline(always)]
    pub fn fam_fnt(&self, n: i32) -> i32 {
        self.equiv(MATH_FONT_BASE + n)
    }

    /// Integer and dimension registers, including the sparse LuaTeX attributes.
    #[inline(always)]
    pub(crate) fn register_value(&self, p: Ptr) -> i32 {
        #[cfg(feature = "luatex")]
        if p >= crate::luatex::attributes::BASE {
            return self.char_codes.attributes.get(p).equiv;
        }
        self.equiv(p)
    }

    /// An entry of the table of equivalents or of the character codes behind it.
    #[inline(always)]
    pub fn entry(&self, p: Ptr) -> EqEntry {
        if p <= EQTB_SIZE {
            self.eqtb.get(p)
        } else {
            self.char_codes.get(p)
        }
    }

    #[inline(always)]
    pub fn set_entry(&mut self, p: Ptr, entry: EqEntry) {
        if p <= EQTB_SIZE {
            self.eqtb.set(p, entry);
        } else {
            self.char_codes.set(p, entry);
        }
    }

    /// The code of character `c` in the table that starts at `base`.
    #[inline(always)]
    pub fn code(&self, base: Ptr, c: i32) -> i32 {
        #[cfg(feature = "luatex")]
        if base == CAT_CODE_BASE && self.config.program == Program::LuaTex {
            return self
                .lua_cat_code(self.equiv(crate::luatex::catcodes::SELECT), c)
                .unwrap_or(OTHER_CHAR);
        }
        if c < 256 && base <= EQTB_SIZE {
            self.equiv(base + c)
        } else {
            self.char_codes.get(code_place(base, c)).equiv
        }
    }

    #[inline(always)]
    pub fn cat_code(&self, n: i32) -> i32 {
        self.code(CAT_CODE_BASE, n)
    }

    #[inline(always)]
    pub fn lc_code(&self, n: i32) -> i32 {
        self.code(LC_CODE_BASE, n)
    }

    #[inline(always)]
    pub fn uc_code(&self, n: i32) -> i32 {
        self.code(UC_CODE_BASE, n)
    }

    #[inline(always)]
    pub fn sf_code(&self, n: i32) -> i32 {
        self.code(SF_CODE_BASE, n)
    }

    #[inline(always)]
    pub fn math_code(&self, n: i32) -> i32 {
        self.code(MATH_CODE_BASE, n)
    }

    #[inline(always)]
    pub fn del_code(&self, n: i32) -> i32 {
        self.code(DEL_CODE_BASE, n)
    }

    #[inline(always)]
    pub fn count(&self, n: i32) -> i32 {
        self.equiv(COUNT_BASE + n)
    }

    #[inline(always)]
    pub fn int_par(&self, n: i32) -> i32 {
        self.equiv(INT_BASE + n)
    }

    #[inline(always)]
    pub fn dimen(&self, n: i32) -> i32 {
        self.equiv(SCALED_BASE + n)
    }

    #[inline(always)]
    pub fn dimen_par(&self, n: i32) -> i32 {
        self.equiv(DIMEN_BASE + n)
    }

    #[inline(always)]
    pub fn cur_font(&self) -> i32 {
        self.equiv(CUR_FONT_LOC)
    }

    /// `box(n):=p`
    #[inline(always)]
    pub fn set_box(&mut self, n: i32, p: Ptr) {
        self.set_equiv(BOX_BASE + n, p);
    }

    #[inline(always)]
    pub fn set_int_par(&mut self, code: i32, value: i32) {
        self.set_equiv(INT_BASE + code, value);
    }

    #[inline(always)]
    pub fn set_dimen_par(&mut self, code: i32, value: i32) {
        self.set_equiv(DIMEN_BASE + code, value);
    }

    /// `text(p)` of a control sequence (256).
    #[inline(always)]
    pub fn cs_text(&self, p: Ptr) -> i32 {
        self.hash.get(p).text
    }

    #[inline(always)]
    pub fn set_cs_text(&mut self, p: Ptr, value: i32) {
        let entry = self.hash.get(p);
        self.hash.set(
            p,
            HashEntry {
                text: value,
                ..entry
            },
        );
    }

    #[inline(always)]
    pub fn cs_next(&self, p: Ptr) -> Ptr {
        self.hash.get(p).next
    }

    #[inline(always)]
    pub fn set_cs_next(&mut self, p: Ptr, value: Ptr) {
        let entry = self.hash.get(p);
        self.hash.set(
            p,
            HashEntry {
                next: value,
                ..entry
            },
        );
    }

    #[inline(always)]
    pub fn font_id_text(&self, f: i32) -> i32 {
        self.cs_text(FONT_ID_BASE + f)
    }

    // --- save stack (274) ------------------------------------------------------

    /// `saved(k)`
    #[inline(always)]
    pub fn saved(&self, k: i32) -> i32 {
        self.save_stack[(self.save_ptr + k) as usize].index
    }

    #[inline]
    pub fn set_saved(&mut self, k: i32, value: i32) {
        self.save_entry(self.save_ptr + k).index = value;
    }

    /// The save stack entry at position `p`; the stack grows when needed.
    #[inline]
    pub fn save_entry(&mut self, p: i32) -> &mut SaveEntry {
        let p = p as usize;
        if p >= self.save_stack.len() {
            self.save_stack.resize(p + 32, SaveEntry::default());
        }
        &mut self.save_stack[p]
    }

    // --- fonts (554 to 558) ----------------------------------------------------

    #[inline(always)]
    pub fn fnt(&self, f: i32) -> &Font {
        &self.fonts[f as usize]
    }

    #[inline(always)]
    pub fn fnt_mut(&mut self, f: i32) -> &mut Font {
        &mut Arc::make_mut(&mut self.fonts)[f as usize]
    }

    /// `char_info(f)(c)`. `c` must be between `bc` and `ec`.
    #[inline(always)]
    pub fn char_info(&self, f: i32, c: i32) -> Word {
        self.font_info.get(self.fnt(f).char_base + c)
    }

    /// `char_exists(i)`
    #[inline(always)]
    pub fn char_exists(&self, i: Word) -> bool {
        i.b0() > 0
    }

    #[inline(always)]
    pub fn char_width(&self, f: i32, i: Word) -> Scaled {
        self.font_info.get(self.fnt(f).width_base + i.b0()).int()
    }

    #[inline(always)]
    pub fn char_italic(&self, f: i32, i: Word) -> Scaled {
        self.font_info
            .get(self.fnt(f).italic_base + i.b2() / 4)
            .int()
    }

    /// `height_depth(i)`
    #[inline(always)]
    pub fn height_depth(&self, i: Word) -> i32 {
        i.b1()
    }

    #[inline(always)]
    pub fn char_height(&self, f: i32, hd: i32) -> Scaled {
        self.font_info.get(self.fnt(f).height_base + hd / 16).int()
    }

    #[inline(always)]
    pub fn char_depth(&self, f: i32, hd: i32) -> Scaled {
        self.font_info.get(self.fnt(f).depth_base + hd % 16).int()
    }

    #[inline(always)]
    pub fn char_tag(&self, i: Word) -> i32 {
        i.b2() % 4
    }

    /// `char_kern(f)(i)`
    #[inline(always)]
    pub fn char_kern(&self, f: i32, i: Word) -> Scaled {
        self.font_info
            .get(self.fnt(f).kern_base + 256 * i.b2() + i.b3())
            .int()
    }

    /// `lig_kern_start(f)(i)`
    #[inline(always)]
    pub fn lig_kern_start(&self, f: i32, i: Word) -> i32 {
        self.fnt(f).lig_kern_base + i.b3()
    }

    /// `lig_kern_restart(f)(i)`
    #[inline(always)]
    pub fn lig_kern_restart(&self, f: i32, i: Word) -> i32 {
        self.fnt(f).lig_kern_base + 256 * i.b2() + i.b3() + 32768 - KERN_BASE_OFFSET
    }

    /// `param(n)(f)`: parameter number `n` of font `f`.
    #[inline(always)]
    pub fn font_param(&self, n: i32, f: i32) -> Scaled {
        self.font_info.get(n + self.fnt(f).param_base).int()
    }

    pub fn slant(&self, f: i32) -> Scaled {
        self.font_param(SLANT_CODE, f)
    }

    pub fn space(&self, f: i32) -> Scaled {
        self.font_param(SPACE_CODE, f)
    }

    pub fn space_stretch(&self, f: i32) -> Scaled {
        self.font_param(SPACE_STRETCH_CODE, f)
    }

    pub fn space_shrink(&self, f: i32) -> Scaled {
        self.font_param(SPACE_SHRINK_CODE, f)
    }

    pub fn x_height(&self, f: i32) -> Scaled {
        self.font_param(X_HEIGHT_CODE, f)
    }

    pub fn quad(&self, f: i32) -> Scaled {
        self.font_param(QUAD_CODE, f)
    }

    pub fn extra_space(&self, f: i32) -> Scaled {
        self.font_param(EXTRA_SPACE_CODE, f)
    }

    // --- strings (40, 41) --------------------------------------------------------

    /// `length(s)`
    #[inline(always)]
    pub fn str_length(&self, s: i32) -> i32 {
        self.str_start.get(s + 1) - self.str_start.get(s)
    }

    /// `cur_length`
    #[inline(always)]
    pub fn cur_length(&self) -> i32 {
        self.pool_ptr - self.str_start.get(self.str_ptr)
    }

    /// The characters of string `s`.
    pub fn str_bytes(&self, s: i32) -> &[u8] {
        let (start, end) = (self.str_start.get(s), self.str_start.get(s + 1));
        &self.str_pool.as_slice()[start as usize..end as usize]
    }

    /// String `s` as text; bytes that are not UTF-8 are replaced.
    pub fn str_text(&self, s: i32) -> String {
        String::from_utf8_lossy(self.str_bytes(s)).into_owned()
    }

    #[inline]
    pub fn append_char(&mut self, c: i32) {
        if c >= 0x80 && self.unicode {
            let mut bytes = [0; 4];
            let length = encode(c, &mut bytes);
            bytes[..length].iter().for_each(|&c| self.append_byte(c));
        } else {
            self.append_byte(c as u8);
        }
    }

    #[inline]
    pub fn append_byte(&mut self, c: u8) {
        self.str_pool.ensure(self.pool_ptr);
        self.str_pool.set(self.pool_ptr, c);
        self.pool_ptr += 1;
    }

    /// The character that starts at `j` in the pool, and the place behind it.
    #[inline(always)]
    pub fn pool_character(&self, j: i32) -> (i32, i32) {
        let c = self.str_pool.get(j);
        if c < 0x80 || !self.unicode {
            return (i32::from(c), j + 1);
        }
        let (c, length) = decode(&self.str_pool.as_slice()[j as usize..]);
        (c, j + length as i32)
    }

    /// The character that starts at `k` in the input buffer, and the place behind it.
    #[inline(always)]
    pub fn buffer_character(&self, k: i32) -> (i32, i32) {
        let c = self.buffer[k as usize];
        if c < 0x80 || !self.unicode {
            return (i32::from(c), k + 1);
        }
        let (c, length) = decode(&self.buffer[k as usize..]);
        (c, k + length as i32)
    }

    /// `flush_char`
    #[inline(always)]
    pub fn flush_char(&mut self) {
        self.pool_ptr -= 1;
    }

    /// `flush_string`
    #[inline(always)]
    pub fn flush_string(&mut self) {
        self.str_ptr -= 1;
        self.pool_ptr = self.str_start.get(self.str_ptr);
    }
}
