//! Hyphenation (parts 40 to 43).
//!
//! The second pass of the line breaker looks for words that can be hyphenated
//! (part 40), finds hyphen positions with the exception dictionary and with
//! Liang's patterns (part 42), and rebuilds the word with discretionary nodes
//! (part 41). Part 43 reads `\patterns` into a linked trie and packs it into the
//! table that is used at run time.

use std::sync::Arc;

use crate::constants::*;
use crate::state::*;
use crate::texxet::formula_boundary;

/// TeX Live's `trie_size` for pdfTeX. This bounds both the linked trie
/// before suffix sharing and the packed table. Both grow on demand.
pub const TRIE_SIZE: i32 = 1_100_000;
const UNICODE_TRIE_SIZE: i32 = 2_000_000;
/// Largest number of different pattern operations.
pub const TRIE_OP_SIZE: i32 = 35_111;

/// Working variables of parts 40 and 41 (sections 892 to 905).
#[derive(Debug, Clone)]
pub struct HyphState {
    // 892
    /// Lowercase codes of the word to be hyphenated, from index 1.
    pub hc: [i32; 66],
    /// Number of letters in `hc`.
    pub hn: i32,
    /// The nodes behind `ha`, up to `hb`, are replaced by the hyphenated word.
    pub ha: Ptr,
    pub hb: Ptr,
    /// Font of the word.
    pub hf: i32,
    /// Like `hc`, before conversion to lowercase.
    pub hu: [i32; 66],
    /// Source origins of the characters in `hu`.
    pub hu_org: [u32; 66],
    pub hyf_char: i32,
    pub init_cur_lang: i32,
    pub init_l_hyf: i32,
    pub init_r_hyf: i32,
    /// Boundary character behind the word.
    pub hyf_bchar: i32,
    // 900
    /// Odd values mark hyphen positions.
    pub hyf: [i32; 66],
    /// Punctuation in front of the word.
    pub init_list: Ptr,
    pub init_lig: bool,
    pub init_lft: bool,
    // 905
    /// First hyphen position inside a ligature, or 0.
    pub hyphen_passed: i32,
}

impl Default for HyphState {
    fn default() -> Self {
        Self {
            hc: [0; 66],
            hn: 0,
            ha: NULL,
            hb: NULL,
            hf: NULL_FONT,
            hu: [0; 66],
            hu_org: [0; 66],
            hyf_char: 0,
            init_cur_lang: 0,
            init_l_hyf: 0,
            init_r_hyf: 0,
            hyf_bchar: 0,
            hyf: [0; 66],
            init_list: NULL,
            init_lig: false,
            init_lft: false,
            hyphen_passed: 0,
        }
    }
}

#[inline(always)]
fn odd(n: i32) -> bool {
    n & 1 != 0
}

// --- part 40: pre-hyphenation -------------------------------------------------

impl Engine {
    /// 934: `set_cur_lang`
    pub fn set_cur_lang(&mut self) {
        let language = self.language();
        self.cur_lang = if (1..=255).contains(&language) {
            language
        } else {
            0
        };
    }

    /// 1362: `adv_past(p)` for a whatsit node.
    pub fn adv_past(&mut self, p: Ptr) {
        if self.subtype(p) == LANGUAGE_NODE {
            self.cur_lang = self.what_lang(p);
            self.l_hyf = self.what_lhm(p);
            self.r_hyf = self.what_rhm(p);
        }
    }

    /// 894: tries to hyphenate the word behind the glue node `cur_p`.
    pub(crate) fn hyphenate_next_word(&mut self, cur_p: Ptr) -> R {
        let mut prev_s = cur_p;
        let mut s = self.link(prev_s);
        if s == NULL {
            return Ok(());
        }
        // 896
        loop {
            let mut first = NULL; // the character node of the possible first letter
            if self.is_char_node(s) {
                first = s;
            } else {
                match self.type_(s) {
                    LIGATURE_NODE => first = self.lig_ptr(s),
                    KERN_NODE if self.subtype(s) == NORMAL => {}
                    #[cfg(feature = "opentype")]
                    WHATSIT_NODE if self.subtype(s) == crate::nativeword::NATIVE_WORD => {
                        return self.hyphenate_native_word(s);
                    }
                    WHATSIT_NODE => self.adv_past(s), // 1363
                    MATH_NODE if formula_boundary(self.subtype(s)).is_none() => {}
                    _ => return Ok(()),
                }
            }
            if first != NULL {
                let c = self.character(first);
                self.hyphen.hf = self.font(first);
                let lower = self.hyph_code(c);
                if lower != 0 {
                    if lower == c || self.uc_hyph() > 0 {
                        break;
                    }
                    return Ok(());
                }
            }
            prev_s = s;
            s = self.link(prev_s);
        }
        let hf = self.hyphen.hf;
        self.hyphen.hyf_char = self.fnt(hf).hyphen_char;
        if !(0..=255).contains(&self.hyphen.hyf_char) {
            return Ok(());
        }
        self.hyphen.ha = prev_s;
        if self.l_hyf + self.r_hyf > 63 {
            return Ok(());
        }
        // 897
        self.hyphen.hn = 0;
        'letters: loop {
            if self.is_char_node(s) {
                if self.font(s) != hf {
                    break;
                }
                let c = self.character(s);
                self.hyphen.hyf_bchar = c;
                if self.hyph_code(c) == 0 || self.hyphen.hn == 63 {
                    break;
                }
                self.hyphen.hb = s;
                self.hyphen.hn += 1;
                self.store_letter(self.hyphen.hn, s);
                self.hyphen.hyf_bchar = NON_CHAR;
            } else if self.type_(s) == LIGATURE_NODE {
                // 898
                if self.font(self.lig_char(s)) != hf {
                    break;
                }
                let mut j = self.hyphen.hn;
                let mut q = self.lig_ptr(s);
                if q > NULL {
                    self.hyphen.hyf_bchar = self.character(q);
                }
                while q > NULL {
                    if self.hyph_code(self.character(q)) == 0 || j == 63 {
                        break 'letters;
                    }
                    j += 1;
                    self.store_letter(j, q);
                    q = self.link(q);
                }
                self.hyphen.hb = s;
                self.hyphen.hn = j;
                self.hyphen.hyf_bchar = if odd(self.subtype(s)) {
                    self.fnt(hf).bchar
                } else {
                    NON_CHAR
                };
            } else if self.type_(s) == KERN_NODE && self.subtype(s) == NORMAL {
                self.hyphen.hb = s;
                self.hyphen.hyf_bchar = self.fnt(hf).bchar;
            } else {
                break;
            }
            s = self.link(s);
        }
        // 899
        if self.hyphen.hn < self.l_hyf + self.r_hyf {
            return Ok(());
        }
        loop {
            if !self.is_char_node(s) {
                match self.type_(s) {
                    LIGATURE_NODE => {}
                    KERN_NODE => {
                        if self.subtype(s) != NORMAL {
                            break;
                        }
                    }
                    WHATSIT_NODE | GLUE_NODE | PENALTY_NODE | INS_NODE | ADJUST_NODE
                    | MARK_NODE => break,
                    MATH_NODE if formula_boundary(self.subtype(s)).is_none() => break,
                    _ => return Ok(()),
                }
            }
            s = self.link(s);
        }
        self.hyphenate()
    }

    /// Stores the character node `p` as letter `k` of the word.
    #[inline]
    fn store_letter(&mut self, k: i32, p: Ptr) {
        let c = self.character(p);
        let k = k as usize;
        self.hyphen.hu[k] = c;
        self.hyphen.hu_org[k] = self.origin(p);
        self.hyphen.hc[k] = self.hyph_code(c);
    }

    /// The first run of letters in a native word after glue takes part in
    /// hyphenation. Positions count Unicode scalars, not bytes or glyphs.
    #[cfg(feature = "opentype")]
    fn hyphenate_native_word(&mut self, p: Ptr) -> R {
        let Some(word) = self.native_word(p).filter(|w| w.is_shaped()).cloned() else {
            return Ok(());
        };
        let next = self.link(p);
        if next != NULL
            && (self.is_char_node(next)
                || !matches!(
                    self.type_(next),
                    WHATSIT_NODE
                        | GLUE_NODE
                        | PENALTY_NODE
                        | INS_NODE
                        | ADJUST_NODE
                        | MARK_NODE
                        | KERN_NODE
                ))
        {
            // In particular, an existing discretionary takes precedence.
            return Ok(());
        }
        let font = self.fnt(word.font);
        if char::from_u32(font.hyphen_char as u32).is_none()
            || font.native.as_ref().is_some_and(|f| f.options().vertical)
            || word.glyphs.windows(2).any(|g| g[0].cluster > g[1].cluster)
        {
            return Ok(());
        }
        let limit = self.hyphenatable_length().clamp(0, 63) as usize;
        let mut prefix = 0;
        let mut letters = 0;
        for c in word.text.chars() {
            let lower = self.hyph_code(c as i32);
            if lower == 0 {
                if letters != 0 {
                    break;
                }
                prefix += 1;
                continue;
            }
            if letters == limit || (letters == 0 && lower != c as i32 && self.uc_hyph() <= 0) {
                return Ok(());
            }
            letters += 1;
            self.hyphen.hc[letters] = lower;
        }
        self.hyphen.hn = letters as i32;
        if letters < 2 || self.hyphen.hn < self.l_hyf + self.r_hyf || !self.find_hyphens() {
            return Ok(());
        }
        let mut breaks = Vec::new();
        for (i, (offset, c)) in word
            .text
            .char_indices()
            .enumerate()
            .skip(prefix + 1)
            .take(letters - 1)
        {
            if !odd(self.hyphen.hyf[i - prefix]) {
                continue;
            }
            // Allow reshaping inside Latin ligatures such as ffi. Elsewhere
            // avoid cutting a combining sequence or a complex shaping cluster.
            if c.is_ascii_alphabetic() || word.glyphs.iter().any(|g| g.cluster as usize == offset) {
                breaks.push((i, offset));
            }
        }
        if breaks.is_empty() {
            return Ok(());
        }
        self.split_native_word(p, &breaks, true)?;
        Ok(())
    }
}

// --- part 41: post-hyphenation --------------------------------------------------

impl Engine {
    /// 895
    pub fn hyphenate(&mut self) -> R {
        if !self.find_hyphens() {
            return Ok(());
        }
        // 902
        for j in self.l_hyf..=self.hyphen.hn - self.r_hyf {
            if odd(self.hyphen.hyf[j as usize]) {
                return self.replace_word();
            }
        }
        Ok(())
    }

    /// 903: replaces the nodes `ha..hb` by nodes that include the discretionary hyphens.
    fn replace_word(&mut self) -> R {
        let (ha, hb, hf) = (self.hyphen.ha, self.hyphen.hb, self.hyphen.hf);
        let q = self.link(hb);
        self.set_link(hb, NULL);
        let r = self.link(ha);
        self.set_link(ha, NULL);
        let bchar = self.hyphen.hyf_bchar;
        // Characters in front of the word can take part in its ligatures.
        let found2;
        let mut prefix = false;
        if self.is_char_node(ha) {
            found2 = self.font(ha) != hf;
            if !found2 {
                prefix = true;
                self.hyphen.init_list = ha;
                self.hyphen.init_lig = false;
                self.hyphen.hu[0] = self.character(ha);
                self.hyphen.hu_org[0] = self.origin(ha);
            }
        } else if self.type_(ha) == LIGATURE_NODE {
            let lig_char = self.lig_char(ha);
            found2 = self.font(lig_char) != hf;
            if !found2 {
                prefix = true;
                self.hyphen.init_list = self.lig_ptr(ha);
                self.hyphen.init_lig = true;
                self.hyphen.init_lft = self.subtype(ha) > 1;
                self.hyphen.hu[0] = self.character(lig_char);
                self.hyphen.hu_org[0] = self.origin(ha);
                if self.hyphen.init_list == NULL && self.hyphen.init_lft {
                    self.hyphen.hu[0] = 256;
                    self.hyphen.init_lig = false;
                }
                self.free_node(ha, SMALL_NODE_SIZE);
            }
        } else {
            found2 = !self.is_char_node(r) && self.type_(r) == LIGATURE_NODE && self.subtype(r) > 1;
        }
        let j;
        let mut s;
        if found2 {
            s = ha;
            j = 0;
            self.hyphen.hu[0] = 256;
            self.hyphen.init_lig = false;
            self.hyphen.init_list = NULL;
        } else if prefix {
            s = self.par.cur_p;
            while self.link(s) != ha {
                s = self.link(s);
            }
            j = 0;
        } else {
            j = 1;
            s = ha;
            self.hyphen.init_list = NULL;
        }
        self.flush_node_list(r);
        s = self.reconstitute_word(j, s, bchar)?;
        self.set_link(s, q);
        self.flush_list(self.hyphen.init_list);
        Ok(())
    }

    /// 913 to 918: appends the hyphenated word to `s`, from position `j`. Returns the
    /// new last node.
    fn reconstitute_word(&mut self, mut j: i32, mut s: Ptr, bchar: i32) -> R<Ptr> {
        let hf = self.hyphen.hf;
        let hn = self.hyphen.hn;
        let hyf_char = self.hyphen.hyf_char;
        loop {
            let mut l = j;
            j = self.reconstitute(j, hn, bchar, hyf_char)? + 1;
            if self.hyphen.hyphen_passed == 0 {
                self.set_link(s, self.link(HOLD_HEAD));
                while self.link(s) > NULL {
                    s = self.link(s);
                }
                if odd(self.hyphen.hyf[(j - 1) as usize]) {
                    l = j;
                    self.hyphen.hyphen_passed = j - 1;
                    self.set_link(HOLD_HEAD, NULL);
                }
            }
            if self.hyphen.hyphen_passed > 0 {
                // 914
                loop {
                    let r = self.get_node(SMALL_NODE_SIZE);
                    self.set_link(r, self.link(HOLD_HEAD));
                    self.set_type(r, DISC_NODE);
                    let mut major_tail = r;
                    let mut r_count = 0;
                    while self.link(major_tail) > NULL {
                        major_tail = self.link(major_tail);
                        r_count += 1;
                    }
                    let mut i = self.hyphen.hyphen_passed;
                    self.hyphen.hyf[i as usize] = 0;

                    // 915
                    let mut minor_tail = NULL;
                    self.set_pre_break(r, NULL);
                    let hyf_node = self.new_character(hf, hyf_char)?;
                    let mut saved = (0, 0);
                    if hyf_node != NULL {
                        i += 1;
                        let k = i as usize;
                        saved = (self.hyphen.hu[k], self.hyphen.hu_org[k]);
                        self.hyphen.hu[k] = hyf_char;
                        self.hyphen.hu_org[k] = 0;
                        self.flush_list(hyf_node);
                    }
                    while l <= i {
                        let font_bchar = self.fnt(hf).bchar;
                        l = self.reconstitute(l, i, font_bchar, NON_CHAR)? + 1;
                        let list = self.link(HOLD_HEAD);
                        if list > NULL {
                            if minor_tail == NULL {
                                self.set_pre_break(r, list);
                            } else {
                                self.set_link(minor_tail, list);
                            }
                            minor_tail = self.last_node(list);
                        }
                    }
                    if hyf_node != NULL {
                        let k = i as usize;
                        (self.hyphen.hu[k], self.hyphen.hu_org[k]) = saved;
                        l = i;
                    }

                    // 916
                    minor_tail = NULL;
                    self.set_post_break(r, NULL);
                    let mut c_loc = 0;
                    let mut c = 0;
                    if self.fnt(hf).bchar_label != NON_ADDRESS {
                        l -= 1;
                        c = self.hyphen.hu[l as usize];
                        c_loc = l as usize;
                        self.hyphen.hu[c_loc] = 256;
                    }
                    while l < j {
                        loop {
                            l = self.reconstitute(l, hn, bchar, NON_CHAR)? + 1;
                            if c_loc > 0 {
                                self.hyphen.hu[c_loc] = c;
                                c_loc = 0;
                            }
                            let list = self.link(HOLD_HEAD);
                            if list > NULL {
                                if minor_tail == NULL {
                                    self.set_post_break(r, list);
                                } else {
                                    self.set_link(minor_tail, list);
                                }
                                minor_tail = self.last_node(list);
                            }
                            if l >= j {
                                break;
                            }
                        }
                        while l > j {
                            // 917
                            j = self.reconstitute(j, hn, bchar, NON_CHAR)? + 1;
                            self.set_link(major_tail, self.link(HOLD_HEAD));
                            while self.link(major_tail) > NULL {
                                major_tail = self.link(major_tail);
                                r_count += 1;
                            }
                        }
                    }

                    // 918
                    if r_count > 127 {
                        self.set_link(s, self.link(r));
                        self.set_link(r, NULL);
                        self.flush_node_list(r);
                    } else {
                        self.set_link(s, r);
                        self.set_replace_count(r, r_count);
                    }
                    s = major_tail;

                    self.hyphen.hyphen_passed = j - 1;
                    self.set_link(HOLD_HEAD, NULL);
                    if !odd(self.hyphen.hyf[(j - 1) as usize]) {
                        break;
                    }
                }
            }
            if j > hn {
                return Ok(s);
            }
        }
    }

    /// The last node of the list `p`, which is not empty.
    fn last_node(&self, mut p: Ptr) -> Ptr {
        while self.link(p) > NULL {
            p = self.link(p);
        }
        p
    }

    /// 908: `append_charnode_to_t`. Returns the new `t`.
    fn append_charnode(&mut self, t: Ptr, c: i32, origin: u32) -> Ptr {
        let p = self.get_avail();
        self.set_link(t, p);
        self.set_font(p, self.hyphen.hf);
        self.set_character(p, c);
        self.set_origin(p, origin);
        p
    }

    /// 908: `set_cur_r`. Returns the new `cur_rh`.
    fn set_cur_r(&mut self, j: i32, n: i32, bchar: i32, hchar: i32) -> i32 {
        self.cur_r = if j < n {
            self.hyphen.hu[(j + 1) as usize]
        } else {
            bchar
        };
        if odd(self.hyphen.hyf[j as usize]) {
            hchar
        } else {
            NON_CHAR
        }
    }

    /// 910: `wrap_lig(test)`. Returns the new `t`.
    fn wrap_lig(&mut self, test: bool, t: Ptr) -> Ptr {
        if !self.ligature_present {
            return t;
        }
        let list = self.link(self.cur_q);
        let p = self.new_ligature(self.hyphen.hf, self.cur_l, list);
        if list != NULL {
            let origin = self.origin(list);
            self.set_origin(p, origin);
            self.set_origin(self.lig_char(p), origin);
        }
        if self.lft_hit {
            self.set_subtype(p, 2);
            self.lft_hit = false;
        }
        if test && self.lig_stack == NULL {
            self.set_subtype(p, self.subtype(p) + 1);
            self.rt_hit = false;
        }
        self.set_link(self.cur_q, p);
        self.ligature_present = false;
        p
    }

    /// 906: makes the nodes for a cut prefix of `hu[j..=n]`, linked from `HOLD_HEAD`,
    /// and returns the last position that it covers.
    pub fn reconstitute(&mut self, j: i32, n: i32, bchar: i32, hchar: i32) -> R<i32> {
        let (mut j, mut bchar, mut hchar) = (j, bchar, hchar);
        let hf = self.hyphen.hf;
        self.hyphen.hyphen_passed = 0;
        let mut t = HOLD_HEAD;
        let mut w = 0;
        self.set_link(HOLD_HEAD, NULL);
        let mut lig_steps = 0;
        // 908
        self.cur_l = self.hyphen.hu[j as usize];
        self.cur_q = t;
        if j == 0 {
            self.ligature_present = self.hyphen.init_lig;
            let mut p = self.hyphen.init_list;
            if self.ligature_present {
                self.lft_hit = self.hyphen.init_lft;
            }
            while p > NULL {
                t = self.append_charnode(t, self.character(p), self.origin(p));
                p = self.link(p);
            }
        } else if self.cur_l < NON_CHAR {
            t = self.append_charnode(t, self.cur_l, self.hyphen.hu_org[j as usize]);
        }
        self.lig_stack = NULL;
        let mut cur_rh = self.set_cur_r(j, n, bchar, hchar);

        'restart: loop {
            // 909
            'done: {
                let mut k;
                let mut q;
                if self.cur_l == NON_CHAR {
                    k = self.fnt(hf).bchar_label;
                    if k == NON_ADDRESS {
                        break 'done;
                    }
                    q = self.font_info.get(k);
                } else {
                    q = self.char_info(hf, self.cur_l);
                    if self.char_tag(q) != LIG_TAG {
                        break 'done;
                    }
                    k = self.lig_kern_start(hf, q);
                    q = self.font_info.get(k);
                    if q.b0() > STOP_FLAG {
                        k = self.lig_kern_restart(hf, q);
                        q = self.font_info.get(k);
                    }
                }
                let test_char = if cur_rh < NON_CHAR {
                    cur_rh
                } else {
                    self.cur_r
                };
                loop {
                    // The bytes of `q`: skip_byte, next_char, op_byte, rem_byte.
                    if q.b1() == test_char && q.b0() <= STOP_FLAG {
                        if cur_rh < NON_CHAR {
                            self.hyphen.hyphen_passed = j;
                            hchar = NON_CHAR;
                            cur_rh = NON_CHAR;
                            continue 'restart;
                        }
                        if hchar < NON_CHAR && odd(self.hyphen.hyf[j as usize]) {
                            self.hyphen.hyphen_passed = j;
                            hchar = NON_CHAR;
                        }
                        let op = q.b2();
                        if op >= KERN_FLAG {
                            w = self.char_kern(hf, q);
                            break 'done;
                        }
                        // 911
                        if self.cur_l == NON_CHAR {
                            self.lft_hit = true;
                        }
                        if j == n && self.lig_stack == NULL {
                            self.rt_hit = true;
                        }
                        lig_steps += 1;
                        if lig_steps % 1000 == 0 {
                            self.check_ligature_loop()?;
                        }
                        match op {
                            1 | 5 => {
                                self.cur_l = q.b3();
                                self.ligature_present = true;
                            }
                            2 | 6 => {
                                self.cur_r = q.b3();
                                if self.lig_stack > NULL {
                                    self.set_character(self.lig_stack, self.cur_r);
                                } else {
                                    self.lig_stack = self.new_lig_item(self.cur_r);
                                    if j == n {
                                        bchar = NON_CHAR;
                                    } else {
                                        let next = (j + 1) as usize;
                                        let p = self.get_avail();
                                        self.set_lig_ptr(self.lig_stack, p);
                                        self.set_character(p, self.hyphen.hu[next]);
                                        self.set_font(p, hf);
                                        self.set_origin(p, self.hyphen.hu_org[next]);
                                    }
                                }
                            }
                            3 => {
                                self.cur_r = q.b3();
                                let p = self.lig_stack;
                                self.lig_stack = self.new_lig_item(self.cur_r);
                                self.set_link(self.lig_stack, p);
                            }
                            7 | 11 => {
                                t = self.wrap_lig(false, t);
                                self.cur_q = t;
                                self.cur_l = q.b3();
                                self.ligature_present = true;
                            }
                            _ => {
                                self.cur_l = q.b3();
                                self.ligature_present = true;
                                if self.lig_stack > NULL {
                                    (t, cur_rh) =
                                        self.pop_lig_stack(t, &mut j, n, bchar, hchar, cur_rh);
                                } else if j == n {
                                    break 'done;
                                } else {
                                    let origin = self.hyphen.hu_org[(j + 1) as usize];
                                    t = self.append_charnode(t, self.cur_r, origin);
                                    j += 1;
                                    cur_rh = self.set_cur_r(j, n, bchar, hchar);
                                }
                            }
                        }
                        if op > 4 && op != 7 {
                            break 'done;
                        }
                        continue 'restart;
                    }
                    if q.b0() >= STOP_FLAG {
                        if cur_rh == NON_CHAR {
                            break 'done;
                        }
                        cur_rh = NON_CHAR;
                        continue 'restart;
                    }
                    k += q.b0() + 1;
                    q = self.font_info.get(k);
                }
            }
            // 910
            t = self.wrap_lig(self.rt_hit, t);
            if w != 0 {
                let p = self.new_kern(w);
                self.set_link(t, p);
                t = p;
                w = 0;
            }
            if self.lig_stack == NULL {
                return Ok(j);
            }
            self.cur_q = t;
            self.cur_l = self.character(self.lig_stack);
            self.ligature_present = true;
            (t, cur_rh) = self.pop_lig_stack(t, &mut j, n, bchar, hchar, cur_rh);
        }
    }

    /// 910: `pop_lig_stack`. Returns the new `t` and `cur_rh`.
    fn pop_lig_stack(
        &mut self,
        mut t: Ptr,
        j: &mut i32,
        n: i32,
        bchar: i32,
        hchar: i32,
        mut cur_rh: i32,
    ) -> (Ptr, i32) {
        let p = self.lig_stack;
        let list = self.lig_ptr(p);
        if list > NULL {
            self.set_link(t, list);
            t = self.link(t);
            *j += 1;
        }
        self.lig_stack = self.link(p);
        self.free_node(p, SMALL_NODE_SIZE);
        if self.lig_stack == NULL {
            cur_rh = self.set_cur_r(*j, n, bchar, hchar);
        } else {
            self.cur_r = self.character(self.lig_stack);
        }
        (t, cur_rh)
    }

    /// 911: `check_interrupt`. A font can contain an endless ligature loop; the host
    /// may stop the engine then.
    fn check_ligature_loop(&mut self) -> R {
        if let Some(host) = &mut self.host.0
            && host.cancelled()
        {
            return Err(Halt::Cancelled);
        }
        Ok(())
    }
}

// --- part 42: finding the hyphens -------------------------------------------------

impl Engine {
    /// 923: sets `hyf` for the word in `hc[1..=hn]`. False when there are neither
    /// exceptions for the word nor patterns for its language.
    fn find_hyphens(&mut self) -> bool {
        let hn = self.hyphen.hn as usize;
        self.hyphen.hyf[..=hn].fill(0);
        if !self.find_exception() {
            let cur_lang = self.cur_lang;
            let r_hyf = self.r_hyf as usize;
            let tables = &*self.hyph;
            let trie = &tables.trie[..];
            // `rh` is `trie_link`, `b1` is `trie_char`, `b0` is `trie_op`.
            let start = trie[cur_lang as usize + 1];
            if start.b1() != cur_lang {
                return false;
            }
            let start = start.rh();
            let op_start = tables.op_start[cur_lang as usize];
            let HyphState { hc, hyf, .. } = &mut self.hyphen;
            hc[0] = 0;
            hc[hn + 1] = 0;
            // One past the alphabet never matches a packed node. It also
            // stops a search at a letter absent from all the patterns.
            let stop = 256 + tables.alphabet.len() as i32;
            if self.unicode {
                for c in &mut hc[1..=hn] {
                    if *c >= 256 {
                        *c = tables
                            .alphabet
                            .binary_search(c)
                            .map_or(stop, |k| k as i32 + 256);
                    }
                }
            }
            hc[hn + 2] = stop;
            for j in 0..=hn + 1 - r_hyf {
                let mut l = j;
                let mut z = trie[(start + hc[l]) as usize];
                while hc[l] == z.b1() {
                    let mut v = z.b0();
                    while v != 0 {
                        // 924
                        let op = (v + op_start) as usize;
                        let i = l - tables.hyf_distance[op] as usize;
                        hyf[i] = hyf[i].max(tables.hyf_num[op]);
                        v = tables.hyf_next[op];
                    }
                    l += 1;
                    z = trie[(z.rh() + hc[l]) as usize];
                }
            }
        }
        self.hyphen.hyf[..self.l_hyf as usize].fill(0);
        self.hyphen.hyf[hn + 1 - self.r_hyf as usize..=hn].fill(0);
        true
    }

    /// 930: looks for the word in the exception dictionary and sets `hyf` if it is there.
    fn find_exception(&mut self) -> bool {
        if self.hyph_exc.count == 0 {
            return false;
        }
        // The language code belongs to the stored words.
        let n = self.hyphen.hn as usize + 1;
        self.hyphen.hc[n] = self.cur_lang;
        let word = &self.hyphen.hc[1..=n];
        let mut h = word[0];
        for c in &word[1..] {
            h = (h + h + c) % HYPH_SIZE;
        }
        // Probe using string pool bytes. Positions still count letters.
        let mut encoded = Vec::new();
        if self.unicode {
            for &c in word {
                crate::encoding::push(c, &mut encoded);
            }
        }
        let len = if self.unicode { encoded.len() } else { n };
        loop {
            // 931
            let k = self.hyph_exc.word[h as usize];
            if k == 0 {
                return false;
            }
            let entry = self.str_bytes(k);
            if entry.len() < len {
                return false;
            }
            if entry.len() == len {
                let ordering = if self.unicode {
                    entry.cmp(&encoded)
                } else {
                    entry
                        .iter()
                        .map(|&c| i32::from(c))
                        .cmp(word.iter().copied())
                };
                match ordering {
                    std::cmp::Ordering::Less => return false,
                    std::cmp::Ordering::Greater => {}
                    std::cmp::Ordering::Equal => {
                        // 932
                        let mut s = self.hyph_exc.list[h as usize];
                        while s != NULL {
                            let position = self.info(s) as usize;
                            self.hyphen.hyf[position] = 1;
                            s = self.link(s);
                        }
                        return true;
                    }
                }
            }
            h = if h > 0 { h - 1 } else { HYPH_SIZE };
        }
    }

    /// 934: `\hyphenation`
    pub fn new_hyph_exceptions(&mut self) -> R {
        self.scan_left_brace()?;
        self.set_cur_lang();
        // 935
        let mut n = 0;
        let mut p = NULL;
        loop {
            self.get_x_token()?;
            if self.cur_cmd == CHAR_NUM {
                self.scan_char_num()?;
                self.cur_chr = self.cur_val;
                self.cur_cmd = CHAR_GIVEN;
            }
            match self.cur_cmd {
                LETTER | OTHER_CHAR | CHAR_GIVEN => {
                    // 937
                    if self.cur_chr == i32::from(b'-') {
                        // 938
                        if n < 63 {
                            let q = self.get_avail();
                            self.set_link(q, p);
                            self.set_info(q, n);
                            p = q;
                        }
                    } else if self.hyph_code(self.cur_chr) == 0 {
                        self.print_err("Not a letter");
                        self.help(&[
                            "Letters in \\hyphenation words must have \\lccode>0.",
                            "Proceed; I'll ignore the character I just read.",
                        ]);
                        self.error()?;
                    } else if n < 63 {
                        n += 1;
                        self.hyphen.hc[n as usize] = self.hyph_code(self.cur_chr);
                    }
                }
                SPACER | RIGHT_BRACE => {
                    if n > 1 {
                        self.enter_exception(n, p)?;
                    }
                    if self.cur_cmd == RIGHT_BRACE {
                        return Ok(());
                    }
                    n = 0;
                    p = NULL;
                }
                _ => {
                    // 936
                    self.print_err("Improper ");
                    self.print_esc("hyphenation");
                    self.print_s(" will be flushed");
                    self.help(&[
                        "Hyphenation exceptions must contain only letters",
                        "and hyphens. But continue; I'll forgive and forget.",
                    ]);
                    self.error()?;
                }
            }
        }
    }

    /// 939: enters the word `hc[1..=n]` with the hyphen positions `p`.
    fn enter_exception(&mut self, n: i32, p: Ptr) -> R {
        let n = n as usize + 1;
        self.hyphen.hc[n] = self.cur_lang;
        let mut h = 0;
        for j in 1..=n {
            let c = self.hyphen.hc[j];
            h = (h + h + c) % HYPH_SIZE;
            self.append_char(c);
        }
        let s = self.make_string();
        self.insert_exception(h, s, p)
    }

    /// 940: puts the word `s` with hash code `h` into the exception dictionary.
    fn insert_exception(&mut self, mut h: i32, mut s: i32, mut p: Ptr) -> R {
        if self.hyph_exc.count == HYPH_SIZE {
            return self.overflow("exception dictionary", HYPH_SIZE);
        }
        let mut table = std::mem::take(&mut self.hyph_exc);
        let exc = Arc::make_mut(&mut table);
        exc.count += 1;
        while exc.word[h as usize] != 0 {
            // 941: the smaller word stays, the other one moves on
            let entry = self.str_bytes(exc.word[h as usize]);
            let word = self.str_bytes(s);
            if (entry.len(), entry) <= (word.len(), word) {
                std::mem::swap(&mut exc.list[h as usize], &mut p);
                std::mem::swap(&mut exc.word[h as usize], &mut s);
            }
            h = if h > 0 { h - 1 } else { HYPH_SIZE };
        }
        exc.word[h as usize] = s;
        exc.list[h as usize] = p;
        self.hyph_exc = table;
        Ok(())
    }
}

// --- part 43: compiling the patterns ------------------------------------------------

/// A table of the pattern compiler is full: arguments for `overflow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TableFull(&'static str, i32);

impl TrieBuild {
    /// 946, 951
    fn start(unicode: bool) -> Self {
        Self {
            limit: if unicode {
                UNICODE_TRIE_SIZE
            } else {
                TRIE_SIZE
            },
            trie_op_hash: vec![0; 2 * TRIE_OP_SIZE as usize + 1],
            trie_used: vec![0; 256],
            trie_op_lang: vec![0],
            trie_op_val: vec![0],
            trie_c: vec![0],
            trie_o: vec![0],
            trie_l: vec![0],
            trie_r: vec![0],
            trie_ptr: 0,
            trie_hash: Vec::new(),
            trie_taken: Vec::new(),
            trie_min: Vec::new(),
        }
    }

    /// 944: `new_trie_op` for language `lang`. Position `h` of `trie_op_hash` is stored
    /// at index `h + TRIE_OP_SIZE`.
    fn new_op(
        &mut self,
        tables: &mut HyphTables,
        lang: i32,
        d: i32,
        n: i32,
        v: i32,
    ) -> Result<i32, TableFull> {
        let mut h = (n + 313 * d + 361 * v + 1009 * lang).abs() % (2 * TRIE_OP_SIZE);
        loop {
            let l = self.trie_op_hash[h as usize] as usize;
            if l == 0 {
                if tables.trie_op_ptr == TRIE_OP_SIZE {
                    return Err(TableFull("pattern memory ops", TRIE_OP_SIZE));
                }
                let used = &mut self.trie_used[lang as usize];
                if *used == MAX_QUARTERWORD {
                    return Err(TableFull(
                        "pattern memory ops per language",
                        MAX_QUARTERWORD - MIN_QUARTERWORD,
                    ));
                }
                *used += 1;
                let u = *used;
                tables.trie_op_ptr += 1;
                tables.hyf_distance.push(d);
                tables.hyf_num.push(n);
                tables.hyf_next.push(v);
                self.trie_op_lang.push(lang);
                self.trie_op_val.push(u);
                self.trie_op_hash[h as usize] = tables.trie_op_ptr;
                return Ok(u);
            }
            if tables.hyf_distance[l] == d
                && tables.hyf_num[l] == n
                && tables.hyf_next[l] == v
                && self.trie_op_lang[l] == lang
            {
                return Ok(self.trie_op_val[l]);
            }
            h = if h > 0 { h - 1 } else { 2 * TRIE_OP_SIZE };
        }
    }

    /// 963: inserts the characters `word` into the linked trie and returns the node of
    /// the last one.
    fn insert(&mut self, word: &[i32]) -> Result<usize, TableFull> {
        let mut q = 0;
        for &c in word {
            let mut p = self.trie_l[q] as usize;
            let mut first_child = true;
            while p > 0 && c > self.trie_c[p] {
                q = p;
                p = self.trie_r[q] as usize;
                first_child = false;
            }
            if p == 0 || c < self.trie_c[p] {
                // 964
                if self.trie_ptr == self.limit {
                    return Err(TableFull("pattern memory", self.limit));
                }
                self.trie_ptr += 1;
                self.trie_r.push(p as i32);
                self.trie_l.push(0);
                self.trie_c.push(c);
                self.trie_o.push(MIN_QUARTERWORD);
                p = self.trie_ptr as usize;
                if first_child {
                    self.trie_l[q] = self.trie_ptr;
                } else {
                    self.trie_r[q] = self.trie_ptr;
                }
            }
            q = p;
        }
        Ok(q)
    }

    /// 945: sorts the operations by language.
    fn sort_ops(&mut self, tables: &mut HyphTables) {
        tables.op_start = vec![0; 256];
        for j in 1..256 {
            tables.op_start[j] = tables.op_start[j - 1] + self.trie_used[j - 1];
        }
        let count = tables.trie_op_ptr as usize;
        // `destination[j]` is `trie_op_hash[j]` in the book.
        let mut destination = vec![0; count + 1];
        for j in 1..=count {
            let start = tables.op_start[self.trie_op_lang[j] as usize];
            destination[j] = (start + self.trie_op_val[j]) as usize;
        }
        for j in 1..=count {
            while destination[j] > j {
                let k = destination[j];
                tables.hyf_distance.swap(j, k);
                tables.hyf_num.swap(j, k);
                tables.hyf_next.swap(j, k);
                destination[j] = destination[k];
                destination[k] = k;
            }
        }
    }

    /// 948: returns `p`, or an equivalent node that was seen before.
    fn node(&mut self, p: usize) -> usize {
        let node = |build: &Self, p: usize| {
            (
                build.trie_c[p],
                build.trie_o[p],
                build.trie_l[p],
                build.trie_r[p],
            )
        };
        let key = node(self, p);
        // The sum can need more than 32 bits.
        let (c, o, l, r) = (key.0 as u64, key.1 as u64, key.2 as u64, key.3 as u64);
        let capacity = self.trie_hash.len() - 1;
        let mut h = ((c + 1009 * o + 2718 * l + 3142 * r) % capacity as u64) as usize;
        loop {
            let q = self.trie_hash[h] as usize;
            if q == 0 {
                self.trie_hash[h] = p as i32;
                return p;
            }
            if node(self, q) == key {
                return q;
            }
            h = if h > 0 { h - 1 } else { capacity };
        }
    }

    /// 949: `compress_trie(p)`. Siblings are handled in a loop, so that the recursion
    /// is only as deep as a pattern is long; the order of the steps is the same.
    fn compress(&mut self, p: usize) -> usize {
        let mut family = Vec::new();
        let mut q = p;
        while q > 0 {
            self.trie_l[q] = self.compress(self.trie_l[q] as usize) as i32;
            family.push(q);
            q = self.trie_r[q] as usize;
        }
        let mut next = 0;
        for &q in family.iter().rev() {
            self.trie_r[q] = next as i32;
            next = self.node(q);
        }
        next
    }

    /// 953: packs the family that starts at node `p`. `trie_hash` is `trie_ref` here.
    fn first_fit(&mut self, tables: &mut HyphTables, p: usize) -> Result<(), TableFull> {
        let trie = &mut tables.trie;
        let width = self.trie_min.len() as i32;
        let c = self.trie_c[p] as usize;
        let mut z = self.trie_min[c] as usize;
        let h = 'found: loop {
            let h = z - c;
            // 954
            if tables.trie_max < h as i32 + width {
                if self.limit <= h as i32 + width {
                    return Err(TableFull("pattern memory", self.limit));
                }
                while tables.trie_max < h as i32 + width {
                    tables.trie_max += 1;
                    self.trie_taken.push(false);
                    trie.push(Word::hh(tables.trie_max + 1, tables.trie_max - 1));
                }
            }
            if !self.trie_taken[h] {
                // 955
                let mut q = self.trie_r[p] as usize;
                while q > 0 && trie[h + self.trie_c[q] as usize].rh() != 0 {
                    q = self.trie_r[q] as usize;
                }
                if q == 0 {
                    break 'found h;
                }
            }
            z = trie[z].rh() as usize;
        };
        // 956
        self.trie_taken[h] = true;
        self.trie_hash[p] = h as i32;
        let mut q = p;
        while q > 0 {
            let z = h + self.trie_c[q] as usize;
            let (mut l, r) = (trie[z].lh(), trie[z].rh());
            trie[r as usize] = trie[r as usize].with_lh(l);
            trie[l as usize] = trie[l as usize].with_rh(r);
            trie[z] = trie[z].with_rh(0);
            let ll = width.min(z as i32);
            while l < ll {
                self.trie_min[l as usize] = r;
                l += 1;
            }
            q = self.trie_r[q] as usize;
        }
        Ok(())
    }

    /// 957: packs the families below the family that starts at `p`.
    fn pack(&mut self, tables: &mut HyphTables, mut p: usize) -> Result<(), TableFull> {
        while p > 0 {
            let q = self.trie_l[p] as usize;
            if q > 0 && self.trie_hash[q] == 0 {
                self.first_fit(tables, q)?;
                self.pack(tables, q)?;
            }
            p = self.trie_r[p] as usize;
        }
        Ok(())
    }

    /// 959: moves the node `p` and its siblings into the packed trie.
    fn fix(&self, trie: &mut [Word], mut p: usize) {
        let z = self.trie_hash[p] as usize;
        while p > 0 {
            let q = self.trie_l[p] as usize;
            let c = self.trie_c[p];
            trie[z + c as usize] = Word::typed(self.trie_o[p], c, self.trie_hash[q]);
            if q > 0 {
                self.fix(trie, q);
            }
            p = self.trie_r[p] as usize;
        }
    }

    /// 966: brings the trie into its final form.
    fn finish(mut self, tables: &mut HyphTables) -> Result<(), TableFull> {
        // Rank only non-byte codes occurring in patterns. Sorting preserves
        // the sibling order required by first_fit and leaves byte codes alone.
        let alphabet = &mut tables.alphabet;
        alphabet.extend(self.trie_c.iter().copied().filter(|&c| c >= 256));
        alphabet.sort_unstable();
        alphabet.dedup();
        let width = 256 + alphabet.len();
        if width > usize::from(u16::MAX) + 1 {
            return Err(TableFull("pattern memory", self.limit));
        }
        if !alphabet.is_empty() {
            for c in &mut self.trie_c {
                if *c >= 256 {
                    *c = 256 + alphabet.binary_search(c).unwrap() as i32;
                }
            }
        }
        // 952
        self.sort_ops(tables);
        // Leave room for probing without reserving the maximum size on
        // every INITEX run, including programs that have no patterns.
        self.trie_hash = vec![0; self.trie_ptr as usize * 2 + 2];
        let root = self.compress(self.trie_l[0] as usize);
        self.trie_l[0] = root as i32;
        self.trie_hash = vec![0; self.trie_ptr as usize + 1];
        self.trie_min = (1..=width as i32).collect();
        self.trie_taken = vec![false];
        tables.trie = vec![Word::hh(1, 0)];
        tables.trie_max = 0;
        if root != 0 {
            self.first_fit(tables, root)?;
            self.pack(tables, root)?;
        }
        // 958
        if root == 0 {
            tables.trie = vec![Word::ZERO; 257];
            tables.trie_max = 256;
        } else {
            self.fix(&mut tables.trie, root);
            let mut r = 0;
            while r <= tables.trie_max {
                let s = tables.trie[r as usize].rh();
                tables.trie[r as usize] = Word::ZERO;
                r = s;
            }
        }
        tables.trie[0] = tables.trie[0].with_b1(i32::from(b'?'));
        tables.trie_not_ready = false;
        Ok(())
    }
}

impl Engine {
    /// 928, 946, 951: initial values of the hyphenation tables.
    pub fn init_hyph_tables(&mut self) {
        if self.unicode {
            self.set_int_par(XETEX_HYPHENATABLE_LENGTH_CODE, 63);
        }
        let size = HYPH_SIZE as usize + 1;
        self.hyph_exc = Arc::new(HyphExceptions {
            word: vec![0; size],
            list: vec![NULL; size],
            count: 0,
        });
        self.hyph = Arc::new(HyphTables {
            trie: Vec::new(),
            alphabet: Vec::new(),
            // Operations are numbered from 1.
            hyf_distance: vec![0],
            hyf_num: vec![0],
            hyf_next: vec![0],
            op_start: vec![0; 256],
            trie_max: 0,
            trie_op_ptr: 0,
            trie_not_ready: true,
            hyph_codes: Default::default(),
        });
        self.trie_build = Some(Arc::new(TrieBuild::start(self.unicode)));
    }

    /// `trie_used[k]`: number of pattern operations of language `k`, for the statistics
    /// of section 1324. Valid when the trie is ready.
    pub fn trie_ops_used(&self, k: i32) -> i32 {
        let start = &self.hyph.op_start;
        let end = start.get(k as usize + 1).copied();
        end.unwrap_or(self.hyph.trie_op_ptr) - start[k as usize]
    }

    /// 944
    pub fn new_trie_op(&mut self, d: i32, n: i32, v: i32) -> R<i32> {
        let build = self
            .trie_build
            .get_or_insert_with(|| Arc::new(TrieBuild::start(self.unicode)));
        let tables = Arc::make_mut(&mut self.hyph);
        match Arc::make_mut(build).new_op(tables, self.cur_lang, d, n, v) {
            Ok(op) => Ok(op),
            Err(TableFull(what, size)) => self.overflow(what, size),
        }
    }

    /// 960: `\patterns`
    pub fn new_patterns(&mut self) -> R {
        if !self.hyph.trie_not_ready {
            self.print_err("Too late for ");
            self.print_esc("patterns");
            self.help(&["All patterns must be given before typesetting begins."]);
            self.error()?;
            let p = self.scan_toks(false, false)?;
            self.set_link(GARBAGE, p);
            self.flush_list(self.def_ref);
            return Ok(());
        }
        self.set_cur_lang();
        self.scan_left_brace()?;
        // 961
        let mut k = 0;
        self.hyphen.hyf[0] = 0;
        let mut digit_sensed = false;
        loop {
            self.get_x_token()?;
            match self.cur_cmd {
                LETTER | OTHER_CHAR => {
                    // 962
                    let digit = self.cur_chr - i32::from(b'0');
                    if digit_sensed || !(0..=9).contains(&digit) {
                        if self.cur_chr == i32::from(b'.') {
                            self.cur_chr = 0;
                        } else {
                            self.cur_chr = self.pattern_letter(self.cur_chr);
                            if self.cur_chr == 0 {
                                self.print_err("Nonletter");
                                self.help(&["(See Appendix H.)"]);
                                self.error()?;
                            }
                        }
                        if k < 63 {
                            k += 1;
                            self.hyphen.hc[k] = self.cur_chr;
                            self.hyphen.hyf[k] = 0;
                            digit_sensed = false;
                        }
                    } else if k < 63 {
                        self.hyphen.hyf[k] = digit;
                        digit_sensed = true;
                    }
                }
                SPACER | RIGHT_BRACE => {
                    if k > 0 {
                        self.insert_pattern(k)?;
                    }
                    if self.cur_cmd == RIGHT_BRACE {
                        self.save_hyph_codes();
                        return Ok(());
                    }
                    k = 0;
                    self.hyphen.hyf[0] = 0;
                    digit_sensed = false;
                }
                _ => {
                    self.print_err("Bad ");
                    self.print_esc("patterns");
                    self.help(&["(See Appendix H.)"]);
                    self.error()?;
                }
            }
        }
    }

    /// 963: enters the pattern `hc[1..=k]` with the numbers `hyf[0..=k]`.
    fn insert_pattern(&mut self, k: usize) -> R {
        // 965
        if self.hyphen.hc[1] == 0 {
            self.hyphen.hyf[0] = 0;
        }
        if self.hyphen.hc[k] == 0 {
            self.hyphen.hyf[k] = 0;
        }
        let mut v = MIN_QUARTERWORD;
        for l in (0..=k).rev() {
            let n = self.hyphen.hyf[l];
            if n != 0 {
                v = self.new_trie_op((k - l) as i32, n, v)?;
            }
        }
        self.hyphen.hc[0] = self.cur_lang;
        let build = self
            .trie_build
            .get_or_insert_with(|| Arc::new(TrieBuild::start(self.unicode)));
        let build = Arc::make_mut(build);
        let q = match build.insert(&self.hyphen.hc[..=k]) {
            Ok(q) => q,
            Err(TableFull(what, size)) => return self.overflow(what, size),
        };
        if std::mem::replace(&mut build.trie_o[q], v) != MIN_QUARTERWORD {
            self.print_err("Duplicate pattern");
            self.help(&["(See Appendix H.)"]);
            self.error()?;
        }
        Ok(())
    }

    /// 966: compresses and packs the patterns. No more patterns can be added then.
    pub fn init_trie(&mut self) -> R {
        let build = self.trie_build.take();
        let build = build.map_or_else(|| TrieBuild::start(self.unicode), Arc::unwrap_or_clone);
        let tables = Arc::make_mut(&mut self.hyph);
        match build.finish(tables) {
            Ok(()) => Ok(()),
            Err(TableFull(what, size)) => self.overflow(what, size),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Box<Engine> {
        let mut engine = Engine::blank(Config::default(), None);
        engine.init_hyph_tables();
        engine
    }

    /// Enters a pattern in the notation of `\patterns`.
    fn add_pattern(engine: &mut Engine, pattern: &str) {
        let mut k = 0;
        engine.hyphen.hyf[0] = 0;
        for c in pattern.chars() {
            if c.is_ascii_digit() {
                engine.hyphen.hyf[k] = c as i32 - 48;
            } else {
                k += 1;
                engine.hyphen.hc[k] = if c == '.' { 0 } else { c as i32 };
                engine.hyphen.hyf[k] = 0;
            }
        }
        engine.insert_pattern(k).unwrap();
    }

    fn hyphenated(engine: &mut Engine, word: &str) -> String {
        (engine.l_hyf, engine.r_hyf) = (2, 3);
        engine.hyphen.hn = word.chars().count() as i32;
        for (k, c) in word.chars().enumerate() {
            engine.hyphen.hc[k + 1] = c as i32;
        }
        let found = engine.find_hyphens();
        let mut result = String::new();
        for (k, c) in word.chars().enumerate() {
            if found && k > 0 && odd(engine.hyphen.hyf[k]) {
                result.push('-');
            }
            result.push(c);
        }
        result
    }

    #[test]
    fn patterns_find_the_hyphens_of_the_texbook_example() {
        let mut engine = engine();
        for pattern in "hy3ph he2n hena4 hen5at 1na n2at 1tio 2io .x1y.".split(' ') {
            add_pattern(&mut engine, pattern);
        }
        engine.init_trie().unwrap();
        assert!(!engine.hyph.trie_not_ready);
        assert!(engine.trie_build.is_none());
        assert_eq!(hyphenated(&mut engine, "hyphenation"), "hy-phen-ation");
        assert_eq!(hyphenated(&mut engine, "concatenation"), "concate-na-tion");
        // The root of the linked trie goes to location 1.
        assert_eq!(engine.hyph.trie[1].b1(), 0);
        // No patterns for this language.
        engine.cur_lang = 7;
        assert_eq!(hyphenated(&mut engine, "hyphenation"), "hyphenation");
    }

    #[test]
    fn languages_have_their_own_operations() {
        let mut engine = engine();
        for (language, pattern) in [(3, "a1b"), (0, "a1b"), (3, "b2c"), (0, "b1c"), (3, "b3c1d")] {
            engine.cur_lang = language;
            add_pattern(&mut engine, pattern);
        }
        assert_eq!(engine.hyph.trie_op_ptr, 4);
        engine.init_trie().unwrap();
        assert_eq!(engine.trie_ops_used(0), 1);
        assert_eq!(engine.trie_ops_used(3), 3);
        assert_eq!(engine.trie_ops_used(255), 0);
        engine.cur_lang = 0;
        assert_eq!(hyphenated(&mut engine, "xabcdefg"), "xa-b-cdefg");
        engine.cur_lang = 3;
        assert_eq!(hyphenated(&mut engine, "xabcdefg"), "xa-b-c-defg");
        assert_eq!(hyphenated(&mut engine, "xabcefg"), "xa-bcefg");
    }

    #[test]
    fn many_byte_patterns_fit_before_their_suffixes_are_shared() {
        let mut engine = engine();
        let suffix = "a".repeat(61);
        for language in 0..16 {
            engine.cur_lang = language;
            for first in 'a'..='x' {
                for second in 'a'..='x' {
                    add_pattern(&mut engine, &format!("{first}{second}1{suffix}"));
                }
            }
        }
        assert!(engine.trie_build.as_ref().unwrap().trie_ptr > 500_000);
        engine.init_trie().unwrap();
        assert!(engine.hyph.trie_max < 500_000);
        let word = format!("xx{suffix}");
        assert_eq!(hyphenated(&mut engine, &word), format!("xx-{suffix}"));
        engine.cur_lang = 16;
        assert_eq!(hyphenated(&mut engine, &word), word);
    }

    #[test]
    fn wide_patterns_do_not_alias_bytes_or_the_end_marker() {
        let mut e = engine();
        e.unicode = true;
        // Same low byte, and one character outside the BMP.
        add_pattern(&mut e, "Ł1𐐀");
        add_pattern(&mut e, "a2Ł");
        e.init_trie().unwrap();
        assert_eq!(e.hyph.alphabet, [0x141, 0x10400]);
        assert_eq!(hyphenated(&mut e, "aŁ𐐀cd"), "aŁ-𐐀cd");
        assert_eq!(hyphenated(&mut e, "aA𐐀cd"), "aA𐐀cd");
        assert_eq!(hyphenated(&mut e, "aŁ한cd"), "aŁ한cd");
        assert_eq!(hyphenated(&mut e, "aŁ𐐀cdŁ"), "aŁ-𐐀cdŁ");
    }

    #[test]
    fn a_unicode_format_preserves_patterns_exceptions_and_saved_lowercase_codes() {
        let config = Config {
            program: Program::XeTex,
            ..Config::default()
        };
        let mut ini = Engine::initex(config, None);
        ini.run(r"\catcode123=1 \catcode125=2 \savinghyphcodes=1 \lccode256=256 \lccode257=256 \lccode66560=66560 \patterns{Ā1𐐀} \hyphenation{aĀ𐐀-bcd} \lccode257=0 \dump");
        let bytes = ini
            .outputs
            .values()
            .find(|bytes| bytes.starts_with(b"texfmt"))
            .unwrap();
        let mut e = Engine::from_format(Config::default(), None, bytes).unwrap();
        assert!(e.unicode);
        assert_eq!(e.lc_code(257), 0);
        assert_eq!(e.hyph_code(257), 256);
        assert_eq!(e.hyph_code(66560), 66560);
        assert_eq!(e.hyph_code(258), 0);
        assert_eq!(hyphenated(&mut e, "aĀ𐐀bcd"), "aĀ𐐀-bcd");
        assert_eq!(hyphenated(&mut e, "aĀ𐐀bbd"), "aĀ-𐐀bbd");
    }

    #[test]
    fn a_trie_without_patterns_hyphenates_nothing() {
        let mut engine = engine();
        engine.init_trie().unwrap();
        assert_eq!(engine.hyph.trie_max, 256);
        for language in [0, 1, 255] {
            engine.cur_lang = language;
            assert_eq!(hyphenated(&mut engine, "hyphenation"), "hyphenation");
        }
    }

    #[test]
    fn exceptions_win_over_patterns() {
        let mut engine = engine();
        add_pattern(&mut engine, "a1b");
        engine.init_trie().unwrap();
        let mut next_node = HI_BASE + 100;
        let mut enter = |engine: &mut Engine, word: &str| {
            let (mut p, mut h, start) = (NULL, 0, engine.pool_ptr);
            for c in word.bytes().chain([0]) {
                if c == b'-' {
                    let n = engine.pool_ptr - start;
                    next_node += 1;
                    engine.mem.set(next_node, Word::hh(p, n));
                    p = next_node;
                } else {
                    h = (h + h + i32::from(c)) % HYPH_SIZE;
                    engine.append_char(i32::from(c));
                }
            }
            engine.str_ptr += 1;
            engine.str_start.set(engine.str_ptr + 1, engine.pool_ptr);
            engine.insert_exception(h, engine.str_ptr, p).unwrap();
        };
        enter(&mut engine, "ta-ble");
        for word in ["abab", "abba", "baba", "bbaa", "cabbage"] {
            enter(&mut engine, word);
        }
        enter(&mut engine, "cab-bag-e");
        enter(&mut engine, "tab-le");
        assert_eq!(engine.hyph_exc.count, 8);
        // A later entry for the same word replaces the earlier one.
        assert_eq!(hyphenated(&mut engine, "table"), "table");
        (engine.l_hyf, engine.r_hyf) = (1, 1);
        assert_eq!(hyphenated(&mut engine, "cabbage"), "cab-bage");
        assert_eq!(hyphenated(&mut engine, "cabbages"), "ca-bbages");
        engine.cur_lang = 1;
        assert_eq!(hyphenated(&mut engine, "cabbage"), "cabbage");
    }
}
