//! Breaking vertical lists into pages: `\vsplit` and the search for the best
//! break in a vertical list (part 44).

use crate::constants::*;
use crate::state::*;

/// How the current node of `vert_break` takes part in the search (973).
enum Step {
    /// A legal breakpoint with this penalty.
    Break(i32),
    UpdateHeights,
    NotFound,
}

impl Engine {
    /// 968
    pub fn prune_page_top(&mut self, mut p: i32) -> R<i32> {
        let mut prev_p = TEMP_HEAD;
        self.set_link(TEMP_HEAD, p);
        while p != NULL {
            match self.type_(p) {
                HLIST_NODE | VLIST_NODE | RULE_NODE => {
                    // 969
                    let q = self.new_skip_param(SPLIT_TOP_SKIP_CODE);
                    self.set_link(prev_p, q);
                    self.set_link(q, p);
                    self.reduce_top_skip(q, self.height(p));
                    p = NULL;
                }
                WHATSIT_NODE | MARK_NODE | INS_NODE => {
                    prev_p = p;
                    p = self.link(prev_p);
                }
                GLUE_NODE | KERN_NODE | PENALTY_NODE => {
                    let q = p;
                    p = self.link(q);
                    self.set_link(q, NULL);
                    self.set_link(prev_p, p);
                    self.flush_node_list(q);
                }
                _ => return self.confusion("pruning"),
            }
        }
        Ok(self.link(TEMP_HEAD))
    }

    /// 969, 1001: shortens the fresh glue in front of a box of height `h`, so
    /// that the first baseline has the distance of the original glue.
    pub(crate) fn reduce_top_skip(&mut self, glue: Ptr, h: Scaled) {
        let spec = self.glue_ptr(glue);
        let w = self.width(spec);
        self.set_width(spec, if w > h { w.wrapping_sub(h) } else { 0 });
    }

    /// 970
    pub fn vert_break(&mut self, mut p: i32, h: i32, d: i32) -> R<i32> {
        let mut prev_p = p; // an initial glue node is not a legal breakpoint
        let mut least_cost = AWFUL_BAD;
        let mut best_place = NULL;
        let mut prev_dp = 0;
        // `active_height[1]` is `cur_height`.
        let mut active_height = [0i32; 7];
        loop {
            // 972
            let step = if p == NULL {
                Step::Break(EJECT_PENALTY)
            } else {
                // 973
                match self.type_(p) {
                    HLIST_NODE | VLIST_NODE | RULE_NODE => {
                        active_height[1] = active_height[1]
                            .wrapping_add(prev_dp)
                            .wrapping_add(self.height(p));
                        prev_dp = self.depth(p);
                        Step::NotFound
                    }
                    WHATSIT_NODE => {
                        // 1365
                        if self.is_sized_whatsit(p) {
                            active_height[1] = active_height[1]
                                .wrapping_add(prev_dp)
                                .wrapping_add(self.height(p));
                            prev_dp = self.depth(p);
                        }
                        Step::NotFound
                    }
                    GLUE_NODE => {
                        if self.precedes_break(prev_p) {
                            Step::Break(0)
                        } else {
                            Step::UpdateHeights
                        }
                    }
                    KERN_NODE => {
                        let t = if self.link(p) == NULL {
                            PENALTY_NODE
                        } else {
                            self.type_(self.link(p))
                        };
                        if t == GLUE_NODE {
                            Step::Break(0)
                        } else {
                            Step::UpdateHeights
                        }
                    }
                    PENALTY_NODE => Step::Break(self.penalty(p)),
                    MARK_NODE | INS_NODE => Step::NotFound,
                    _ => return self.confusion("vertbreak"),
                }
            };
            let mut update_heights = matches!(step, Step::UpdateHeights);
            if let Step::Break(pi) = step {
                // 974
                if pi < INF_PENALTY {
                    // 975
                    let cur_height = active_height[1];
                    let mut b = if cur_height < h {
                        if active_height[3] != 0 || active_height[4] != 0 || active_height[5] != 0 {
                            0
                        } else {
                            self.badness(h.wrapping_sub(cur_height), active_height[2])
                        }
                    } else if cur_height.wrapping_sub(h) > active_height[6] {
                        AWFUL_BAD
                    } else {
                        self.badness(cur_height.wrapping_sub(h), active_height[6])
                    };
                    if b < AWFUL_BAD {
                        b = if pi <= EJECT_PENALTY {
                            pi
                        } else if b < INF_BAD {
                            b + pi
                        } else {
                            DEPLORABLE
                        };
                    }
                    if b <= least_cost {
                        best_place = p;
                        least_cost = b;
                        self.best_height_plus_depth = cur_height.wrapping_add(prev_dp);
                    }
                    if b == AWFUL_BAD || pi <= EJECT_PENALTY {
                        return Ok(best_place);
                    }
                }
                update_heights = matches!(self.type_(p), GLUE_NODE..=KERN_NODE);
            }
            if update_heights {
                // 976
                let mut q = p;
                if self.type_(p) != KERN_NODE {
                    q = self.glue_ptr(p);
                    let order = 2 + self.stretch_order(q) as usize;
                    active_height[order] = active_height[order].wrapping_add(self.stretch(q));
                    active_height[6] = active_height[6].wrapping_add(self.shrink(q));
                    if self.shrink_order(q) != NORMAL && self.shrink(q) != 0 {
                        self.print_err("Infinite glue shrinkage found in box being split");
                        self.help(&[
                            "The box you are \\vsplitting contains some infinitely",
                            "shrinkable glue, e.g., `\\vss' or `\\vskip 0pt minus 1fil'.",
                            "Such glue doesn't belong there; but you can safely proceed,",
                            "since the offensive shrinkability has been made finite.",
                        ]);
                        self.error()?;
                        q = self.make_shrink_finite(p);
                    }
                }
                active_height[1] = active_height[1]
                    .wrapping_add(prev_dp)
                    .wrapping_add(self.width(q));
                prev_dp = 0;
            }
            // 972, `not_found`
            if prev_dp > d {
                active_height[1] = active_height[1].wrapping_add(prev_dp).wrapping_sub(d);
                prev_dp = d;
            }
            prev_p = p;
            p = self.link(prev_p);
        }
    }

    /// 976, 1004: gives the glue node `p` its own specification with a shrink
    /// component of order `normal`, and returns that.
    pub(crate) fn make_shrink_finite(&mut self, p: Ptr) -> Ptr {
        let q = self.glue_ptr(p);
        let r = self.new_spec(q);
        self.set_shrink_order(r, NORMAL);
        self.delete_glue_ref(q);
        self.set_glue_ptr(p, r);
        r
    }

    /// 977
    pub fn vsplit(&mut self, n: i32, h: i32) -> R<i32> {
        const FIRST: usize = SPLIT_FIRST_MARK_CODE as usize;
        const BOT: usize = SPLIT_BOT_MARK_CODE as usize;
        let v = self.box_(n);
        if self.cur_mark[FIRST] != NULL {
            self.delete_token_ref(self.cur_mark[FIRST]);
            self.cur_mark[FIRST] = NULL;
            self.delete_token_ref(self.cur_mark[BOT]);
            self.cur_mark[BOT] = NULL;
        }
        // 978
        if v == NULL {
            return Ok(NULL);
        }
        if self.type_(v) != VLIST_NODE {
            self.print_err("");
            self.print_esc("vsplit");
            self.print_s(" needs a ");
            self.print_esc("vbox");
            self.help(&[
                "The box you are trying to split is an \\hbox.",
                "I can't split such a box, so I'll leave it alone.",
            ]);
            self.error()?;
            return Ok(NULL);
        }
        let q = self.vert_break(self.list_ptr(v), h, self.split_max_depth())?;
        // 979
        let mut p = self.list_ptr(v);
        if p == q {
            self.set_list_ptr(v, NULL);
        } else {
            loop {
                if self.type_(p) == MARK_NODE {
                    let mark = self.mark_ptr(p);
                    if self.cur_mark[FIRST] == NULL {
                        self.cur_mark[FIRST] = mark;
                        self.cur_mark[BOT] = mark;
                        self.set_token_ref_count(mark, self.token_ref_count(mark) + 2);
                    } else {
                        self.delete_token_ref(self.cur_mark[BOT]);
                        self.cur_mark[BOT] = mark;
                        self.add_token_ref(mark);
                    }
                }
                if self.link(p) == q {
                    self.set_link(p, NULL);
                    break;
                }
                p = self.link(p);
            }
        }
        let q = self.prune_page_top(q)?;
        let p = self.list_ptr(v);
        self.free_node(v, BOX_NODE_SIZE);
        if q == NULL {
            self.set_box(n, NULL); // the `eq_level` of the box stays the same
        } else {
            let b = self.vpack(q, 0, ADDITIONAL)?;
            self.set_box(n, b);
        }
        self.vpackage(p, h, EXACTLY, self.split_max_depth())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a vertical list from (type, size) pairs, 10 words per node.
    fn vlist(e: &mut Engine, nodes: &[(i32, i32)]) -> Vec<Ptr> {
        let at: Vec<Ptr> = (0..nodes.len()).map(|k| 1000 + 10 * k as i32).collect();
        for (k, &(kind, size)) in nodes.iter().enumerate() {
            let p = at[k];
            e.set_type(p, kind);
            e.set_link(p, at.get(k + 1).copied().unwrap_or(NULL));
            match kind {
                HLIST_NODE => {
                    e.set_height(p, size);
                    e.set_depth(p, 3);
                }
                PENALTY_NODE => e.set_penalty(p, size),
                GLUE_NODE => e.set_glue_ptr(p, size),
                _ => e.set_width(p, size),
            }
        }
        at
    }

    #[test]
    fn vert_break_finds_the_cheapest_place() {
        let mut e = Engine::blank(Config::default(), None);
        let spec = 500;
        e.set_width(spec, 5);
        e.set_stretch_order(spec, FIL);
        e.set_stretch(spec, 1);
        let at = vlist(
            &mut e,
            &[
                (HLIST_NODE, 10),
                (GLUE_NODE, spec),
                (HLIST_NODE, 10),
                (PENALTY_NODE, 20),
                (HLIST_NODE, 10),
                (PENALTY_NODE, -5),
                (HLIST_NODE, 10),
                (PENALTY_NODE, EJECT_PENALTY),
                (HLIST_NODE, 10),
            ],
        );
        // A forced break ends the search.
        assert_eq!(e.vert_break(at[1], 1000, 1), Ok(at[7]));
        assert_eq!(e.best_height_plus_depth, 5 + 3 * (10 + 3));
        // Too small a height: all later places are awful.
        assert_eq!(e.vert_break(at[1], 34, 1), Ok(at[5]));
        assert_eq!(e.best_height_plus_depth, 5 + 2 * (10 + 3));
    }

    #[test]
    fn top_skip_shrinks_by_the_height_of_the_box() {
        let mut e = Engine::blank(Config::default(), None);
        e.set_glue_ptr(1000, 500);
        e.set_width(500, 10);
        e.reduce_top_skip(1000, 7);
        assert_eq!(e.width(500), 3);
        e.reduce_top_skip(1000, 3);
        assert_eq!(e.width(500), 0);
    }
}
