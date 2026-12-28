//! Allocation of node memory and construction of the common nodes (parts 9 to 11).
//!
//! The two regions of the book do not grow towards each other here: nodes of two
//! or more words lie in `MEM_BOT..HI_BASE`, one-word nodes from `HI_BASE` up.

use crate::constants::*;
use crate::state::*;

/// Words of each region that may be in use before `check_memory` stops the job.
/// The rest is a reserve for one long operation between two checks.
const REGION_LIMIT: i32 = HI_BASE / 4 * 3;

impl Engine {
    /// 120
    pub fn get_avail(&mut self) -> i32 {
        let p = if self.avail != NULL {
            let p = self.avail;
            self.avail = self.link(p);
            p
        } else {
            self.mem_end += 1;
            self.mem.ensure(self.mem_end);
            self.org.ensure(self.mem_end);
            self.mem_end
        };
        self.set_link(p, NULL);
        self.set_origin(p, 0);
        self.dyn_used += 1;
        p
    }

    /// 121
    #[inline]
    pub fn free_avail(&mut self, p: i32) {
        self.set_link(p, self.avail);
        self.avail = p;
        self.dyn_used -= 1;
    }

    /// 123
    pub fn flush_list(&mut self, p: i32) {
        if p != NULL {
            let mut r = p;
            let mut q;
            loop {
                q = r;
                r = self.link(r);
                self.dyn_used -= 1;
                if r == NULL {
                    break;
                }
            }
            self.set_link(q, self.avail);
            self.avail = p;
        }
    }

    /// 125: there is one free list per node size instead of the ring of empty
    /// nodes, so nodes are never split or merged.
    pub fn get_node(&mut self, s: i32) -> i32 {
        let head = self.free_nodes.get(s as usize).copied().unwrap_or(NULL);
        let r = if head != NULL {
            self.free_nodes[s as usize] = self.link(head);
            head
        } else {
            let r = self.lo_mem_max;
            assert!(s <= HI_BASE - r, "node memory exhausted");
            self.lo_mem_max += s;
            r
        };
        self.set_link(r, NULL);
        for k in r..r + s {
            if self.origin(k) != 0 {
                self.set_origin(k, 0);
            }
        }
        self.var_used += s;
        r
    }

    /// 130
    pub fn free_node(&mut self, p: i32, s: i32) {
        let size = s as usize;
        if size >= self.free_nodes.len() {
            self.free_nodes.resize(size + 1, NULL);
        }
        self.set_link(p, self.free_nodes[size]);
        self.free_nodes[size] = p;
        self.var_used -= s;
    }

    /// The overflow stop of sections 120 and 125. `get_avail` and `get_node`
    /// cannot stop the job themselves, so a place that is reached regularly has
    /// to call this.
    #[inline]
    pub fn check_memory(&mut self) -> R {
        if self.lo_mem_max > REGION_LIMIT || self.mem_end - HI_BASE > REGION_LIMIT {
            self.runaway();
            return self.overflow("main memory size", 2 * REGION_LIMIT);
        }
        Ok(())
    }

    /// 136
    pub fn new_null_box(&mut self) -> i32 {
        let p = self.get_node(BOX_NODE_SIZE);
        self.set_type(p, HLIST_NODE);
        self.set_subtype(p, MIN_QUARTERWORD);
        self.set_width(p, 0);
        self.set_depth(p, 0);
        self.set_height(p, 0);
        self.set_shift_amount(p, 0);
        self.set_list_ptr(p, NULL);
        self.set_glue_sign(p, NORMAL);
        self.set_glue_order(p, NORMAL);
        self.set_glue_set(p, 0.0);
        p
    }

    /// 139
    pub fn new_rule(&mut self) -> i32 {
        let p = self.get_node(RULE_NODE_SIZE);
        self.set_type(p, RULE_NODE);
        self.set_subtype(p, 0);
        self.set_width(p, NULL_FLAG);
        self.set_depth(p, NULL_FLAG);
        self.set_height(p, NULL_FLAG);
        p
    }

    /// 144: the node gets the origin of the first character in `q`.
    pub fn new_ligature(&mut self, f: i32, c: i32, q: i32) -> i32 {
        let p = self.get_node(SMALL_NODE_SIZE);
        self.set_type(p, LIGATURE_NODE);
        let lig_char = self.lig_char(p);
        self.set_font(lig_char, f);
        self.set_character(lig_char, c);
        self.set_lig_ptr(p, q);
        self.set_subtype(p, 0);
        if q != NULL {
            self.set_origin(p, self.origin(q));
        }
        p
    }

    /// 144
    pub fn new_lig_item(&mut self, c: i32) -> i32 {
        let p = self.get_node(SMALL_NODE_SIZE);
        self.set_character(p, c);
        self.set_lig_ptr(p, NULL);
        p
    }

    /// 145
    pub fn new_disc(&mut self) -> i32 {
        let p = self.get_node(SMALL_NODE_SIZE);
        self.set_type(p, DISC_NODE);
        self.set_replace_count(p, 0);
        self.set_pre_break(p, NULL);
        self.set_post_break(p, NULL);
        p
    }

    /// 147
    pub fn new_math(&mut self, w: i32, s: i32) -> i32 {
        let p = self.get_node(SMALL_NODE_SIZE);
        self.set_type(p, MATH_NODE);
        self.set_subtype(p, s);
        self.set_width(p, w);
        p
    }

    /// 151
    pub fn new_spec(&mut self, p: i32) -> i32 {
        let q = self.get_node(GLUE_SPEC_SIZE);
        self.copy_word(q, p);
        self.set_glue_ref_count(q, NULL);
        self.set_width(q, self.width(p));
        self.set_stretch(q, self.stretch(p));
        self.set_shrink(q, self.shrink(p));
        q
    }

    /// 152
    pub fn new_param_glue(&mut self, n: i32) -> i32 {
        let p = self.get_node(SMALL_NODE_SIZE);
        self.set_type(p, GLUE_NODE);
        self.set_subtype(p, n + 1);
        self.set_leader_ptr(p, NULL);
        // 224
        let q = self.glue_par(n);
        self.set_glue_ptr(p, q);
        self.add_glue_ref(q);
        p
    }

    /// 153
    pub fn new_glue(&mut self, q: i32) -> i32 {
        let p = self.get_node(SMALL_NODE_SIZE);
        self.set_type(p, GLUE_NODE);
        self.set_subtype(p, NORMAL);
        self.set_leader_ptr(p, NULL);
        self.set_glue_ptr(p, q);
        self.add_glue_ref(q);
        p
    }

    /// 154
    pub fn new_skip_param(&mut self, n: i32) -> i32 {
        self.temp_ptr = self.new_spec(self.glue_par(n));
        let p = self.new_glue(self.temp_ptr);
        self.set_glue_ref_count(self.temp_ptr, NULL);
        self.set_subtype(p, n + 1);
        p
    }

    /// 156
    pub fn new_kern(&mut self, w: i32) -> i32 {
        let p = self.get_node(SMALL_NODE_SIZE);
        self.set_type(p, KERN_NODE);
        self.set_subtype(p, NORMAL);
        self.set_width(p, w);
        p
    }

    /// 158
    pub fn new_penalty(&mut self, m: i32) -> i32 {
        let p = self.get_node(SMALL_NODE_SIZE);
        self.set_type(p, PENALTY_NODE);
        self.set_subtype(p, 0);
        self.set_penalty(p, m);
        p
    }

    /// 164: the glue specifications and list heads that are always present.
    /// `initialize` calls this.
    pub fn init_static_memory(&mut self) {
        for k in MEM_BOT..=LO_MEM_STAT_MAX {
            self.mem.set(k, Word::ZERO);
        }
        for k in (MEM_BOT..=LO_MEM_STAT_MAX).step_by(GLUE_SPEC_SIZE as usize) {
            self.set_glue_ref_count(k, NULL + 1);
            self.set_stretch_order(k, NORMAL);
            self.set_shrink_order(k, NORMAL);
        }
        self.set_stretch(FIL_GLUE, UNITY);
        self.set_stretch_order(FIL_GLUE, FIL);
        self.set_stretch(FILL_GLUE, UNITY);
        self.set_stretch_order(FILL_GLUE, FILL);
        self.set_stretch(SS_GLUE, UNITY);
        self.set_stretch_order(SS_GLUE, FIL);
        self.set_shrink(SS_GLUE, UNITY);
        self.set_shrink_order(SS_GLUE, FIL);
        self.set_stretch(FIL_NEG_GLUE, -UNITY);
        self.set_stretch_order(FIL_NEG_GLUE, FIL);
        self.free_nodes.clear();
        self.lo_mem_max = LO_MEM_STAT_MAX + 1;
        for k in HI_BASE..=HI_MEM_STAT_MAX {
            self.mem.set(k, Word::ZERO);
        }
        // 790
        self.set_info(OMIT_TEMPLATE, END_TEMPLATE_TOKEN);
        // 797
        self.set_link(END_SPAN, MAX_QUARTERWORD + 1);
        self.set_info(END_SPAN, NULL);
        // 820
        self.set_type(LAST_ACTIVE, HYPHENATED);
        self.set_line_number(LAST_ACTIVE, MAX_HALFWORD);
        self.set_subtype(LAST_ACTIVE, 0);
        // 981
        self.set_subtype(PAGE_INS_HEAD, 255);
        self.set_type(PAGE_INS_HEAD, SPLIT_UP);
        self.set_link(PAGE_INS_HEAD, PAGE_INS_HEAD);
        // 988
        self.set_type(PAGE_HEAD, GLUE_NODE);
        self.set_subtype(PAGE_HEAD, NORMAL);
        self.avail = NULL;
        self.mem_end = HI_MEM_STAT_MAX;
        self.var_used = LO_MEM_STAT_MAX + 1 - MEM_BOT;
        self.dyn_used = HI_MEM_STAT_USAGE;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Box<Engine> {
        let mut e = Engine::blank(Config::default(), None);
        e.init_static_memory();
        e
    }

    #[test]
    fn words_are_recycled_and_counted() {
        let mut e = engine();
        let (var_used, dyn_used) = (e.var_used, e.dyn_used);
        assert_eq!((var_used, dyn_used), (20, 14));

        let list = e.get_avail();
        assert_eq!(list, HI_MEM_STAT_MAX + 1);
        let next = e.get_avail();
        e.set_origin(next, 5);
        e.set_link(list, next);
        e.flush_list(list);
        assert_eq!((e.dyn_used, e.avail), (dyn_used, list));
        assert_eq!(e.get_avail(), list);
        let again = e.get_avail();
        assert_eq!((again, e.link(again), e.origin(again)), (next, NULL, 0));
        e.free_avail(again);
        e.free_avail(list);
        assert_eq!(e.dyn_used, dyn_used);

        let p = e.new_kern(3);
        assert!(!e.is_char_node(p));
        let b = e.new_null_box();
        assert_eq!(e.var_used, var_used + SMALL_NODE_SIZE + BOX_NODE_SIZE);
        e.set_origin(p + 1, 7);
        e.free_node(p, SMALL_NODE_SIZE);
        e.free_node(b, BOX_NODE_SIZE);
        assert_eq!(e.var_used, var_used);
        let q = e.new_penalty(-50);
        assert_eq!((q, e.type_(q), e.penalty(q)), (p, PENALTY_NODE, -50));
        assert_eq!((e.link(q), e.origin(q + 1)), (NULL, 0));
    }

    #[test]
    fn glue_nodes_count_their_references() {
        let mut e = engine();
        let p = e.new_glue(FILL_GLUE);
        assert_eq!((e.type_(p), e.subtype(p)), (GLUE_NODE, NORMAL));
        assert_eq!((e.glue_ptr(p), e.leader_ptr(p)), (FILL_GLUE, NULL));
        assert_eq!(e.glue_ref_count(FILL_GLUE), 2);

        e.set_equiv(GLUE_BASE + PAR_SKIP_CODE, SS_GLUE);
        let p = e.new_param_glue(PAR_SKIP_CODE);
        assert_eq!((e.glue_ptr(p), e.subtype(p)), (SS_GLUE, PAR_SKIP_CODE + 1));
        assert_eq!(e.glue_ref_count(SS_GLUE), 2);

        let p = e.new_skip_param(PAR_SKIP_CODE);
        let spec = e.glue_ptr(p);
        assert_eq!((spec, e.glue_ref_count(spec)), (e.temp_ptr, NULL));
        assert_eq!((e.stretch(spec), e.shrink_order(spec)), (UNITY, FIL));
        assert_eq!(e.subtype(p), PAR_SKIP_CODE + 1);
        assert_eq!(e.glue_ref_count(SS_GLUE), 2);
    }
}
