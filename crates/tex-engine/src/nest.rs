//! The semantic nest: the stack of lists and modes under construction (part 16).

use crate::constants::*;
use crate::state::*;

/// `prev_graf` of a paragraph that starts with the default language data:
/// language 0 and both hyphenation minimums as in plain TeX (218).
const PLAIN_LANGUAGE_DATA: i32 = 0o40600000;

impl Engine {
    /// 211
    pub fn print_mode(&mut self, m: i32) {
        let kind = m.abs() / (MAX_COMMAND + 1);
        self.print_s(match (m.signum(), kind) {
            (1, 0) => "vertical",
            (1, 1) => "horizontal",
            (1, 2) => "display math",
            (0, _) => "no",
            (-1, 0) => "internal vertical",
            (-1, 1) => "restricted horizontal",
            (-1, 2) => "math",
            _ => "",
        });
        self.print_s(" mode");
    }

    /// 216
    pub fn push_nest(&mut self) -> R {
        let nest_ptr = self.nest.len() as i32;
        if nest_ptr > self.max_nest_stack {
            self.max_nest_stack = nest_ptr;
        }
        self.nest.push(self.cur_list);
        self.cur_list.head = self.get_avail();
        self.cur_list.tail = self.cur_list.head;
        self.cur_list.prev_graf = 0;
        self.cur_list.mode_line = self.current_line();
        self.cur_list.delim_ptr = NULL;
        self.cur_list.open_segments = NULL;
        self.cur_list.display_frame = NULL;
        Ok(())
    }

    /// 217
    pub fn pop_nest(&mut self) {
        self.free_avail(self.cur_list.head);
        if let Some(list) = self.nest.pop() {
            self.cur_list = list;
        }
    }

    /// 218
    pub fn show_activities(&mut self) {
        self.print_nl("");
        self.print_ln();
        for p in (0..=self.nest.len()).rev() {
            let list = self.nest.get(p).copied().unwrap_or(self.cur_list);
            let m = list.mode;
            self.print_nl("### ");
            self.print_mode(m);
            self.print_s(" entered at line ");
            self.print_line(list.mode_line);
            if m == HMODE && list.prev_graf != PLAIN_LANGUAGE_DATA {
                self.print_s(" (language");
                self.print_int(list.prev_graf % 0o200000);
                self.print_s(":hyphenmin");
                self.print_int(list.prev_graf / 0o20000000);
                self.print_char(i32::from(b','));
                self.print_int((list.prev_graf / 0o200000) % 0o100);
                self.print_char(i32::from(b')'));
            }
            if list.mode_line.number < 0 {
                self.print_s(" (\\output routine)");
            }
            if p == 0 {
                self.show_current_page();
                if self.link(CONTRIB_HEAD) != NULL {
                    self.print_nl("### recent contributions:");
                }
            }
            self.show_box(self.link(list.head));
            // 219
            match m.abs() / (MAX_COMMAND + 1) {
                0 => {
                    self.print_nl("prevdepth ");
                    if list.prev_depth <= self.ignored_depth() {
                        self.print_s("ignored");
                    } else {
                        self.print_scaled(list.prev_depth);
                    }
                    if list.prev_graf != 0 {
                        self.print_s(", prevgraf ");
                        self.print_int(list.prev_graf);
                        self.print_s(" line");
                        if list.prev_graf != 1 {
                            self.print_char(i32::from(b's'));
                        }
                    }
                }
                1 => {
                    self.print_nl("spacefactor ");
                    self.print_int(list.space_factor);
                    if m > 0 && list.clang > 0 {
                        self.print_s(", current language ");
                        self.print_int(list.clang);
                    }
                }
                _ => {
                    if list.incompleat_noad != NULL {
                        self.print_s("this will begin denominator of:");
                        self.show_box(list.incompleat_noad);
                    }
                }
            }
        }
    }

    /// 986
    fn show_current_page(&mut self) {
        if self.page_tail == PAGE_HEAD {
            return;
        }
        self.print_nl("### current page:");
        if self.output_active {
            self.print_s(" (held over for next output)");
        }
        self.show_box(self.link(PAGE_HEAD));
        if self.page_contents <= EMPTY {
            return;
        }
        self.print_nl("total height ");
        self.print_totals();
        self.print_nl(" goal height ");
        self.print_scaled(self.page_so_far[0]);
        let mut r = self.link(PAGE_INS_HEAD);
        while r != PAGE_INS_HEAD {
            self.print_ln();
            self.print_esc("insert");
            let n = self.subtype(r);
            self.print_int(n);
            self.print_s(" adds ");
            let scale = self.count(n);
            let mut t = self.height(r);
            if scale != 1000 {
                t = self.x_over_n(t, 1000).wrapping_mul(scale);
            }
            self.print_scaled(t);
            if self.type_(r) == SPLIT_UP {
                let mut q = PAGE_HEAD;
                let mut t = 0;
                loop {
                    q = self.link(q);
                    if self.type_(q) == INS_NODE && self.subtype(q) == self.subtype(r) {
                        t += 1;
                    }
                    if q == self.broken_ins(r) || q == NULL {
                        break;
                    }
                }
                self.print_s(", #");
                self.print_int(t);
                self.print_s(" might split");
            }
            r = self.link(r);
        }
    }
}
