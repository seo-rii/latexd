//! Type 1 font programs: reading, glyph subsets and outlines.
//!
//! The file format is described in "Adobe Type 1 Font Format" (1990). A subset
//! keeps the private dictionary as it is, except for unused subroutines, which
//! become a bare `return`, and unused glyphs, which are left out.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

const EEXEC_KEY: u16 = 55665;
const CHARSTRING_KEY: u16 = 4330;
const C1: u16 = 52845;
const C2: u16 = 22719;

fn decrypt(data: &[u8], mut key: u16) -> Vec<u8> {
    data.iter()
        .map(|&cipher| {
            let plain = cipher ^ (key >> 8) as u8;
            key = (u16::from(cipher).wrapping_add(key))
                .wrapping_mul(C1)
                .wrapping_add(C2);
            plain
        })
        .collect()
}

fn encrypt(data: &[u8], mut key: u16) -> Vec<u8> {
    data.iter()
        .map(|&plain| {
            let cipher = plain ^ (key >> 8) as u8;
            key = (u16::from(cipher).wrapping_add(key))
                .wrapping_mul(C1)
                .wrapping_add(C2);
            cipher
        })
        .collect()
}

/// A parsed Type 1 font program.
#[derive(Debug, Clone)]
pub struct Type1Font {
    /// Everything up to and including `eexec`.
    clear: Vec<u8>,
    /// Private part without its four random bytes, up to the `Subrs` array.
    private_head: Vec<u8>,
    /// Text between the last subroutine and the first glyph.
    private_middle: Vec<u8>,
    /// Text after the last glyph.
    private_tail: Vec<u8>,
    /// Bytes at the start of each charstring that carry no meaning; negative
    /// when charstrings are not encrypted.
    len_iv: i32,
    /// Names of the procedures that read and store charstrings.
    rd: String,
    np: String,
    nd: String,
    subrs: Vec<Vec<u8>>,
    glyphs: BTreeMap<String, Vec<u8>>,
    /// Built-in encoding by character code.
    pub encoding: Vec<Option<String>>,
    pub font_name: String,
    pub font_matrix: [f64; 6],
    pub font_bbox: [f64; 4],
    pub italic_angle: f64,
    pub is_fixed_pitch: bool,
}

/// The three parts that a PDF `FontFile` stream needs.
#[derive(Debug, Clone)]
pub struct Type1Subset {
    pub data: Vec<u8>,
    pub length1: usize,
    pub length2: usize,
    pub length3: usize,
}

/// Splits PFB segments or a PFA file into clear text and binary data.
fn split_segments(data: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    if data.first() == Some(&0x80) {
        let (mut clear, mut binary, mut at) = (Vec::new(), Vec::new(), 0);
        while data.get(at) == Some(&0x80) {
            let kind = *data.get(at + 1)?;
            if kind == 3 {
                break;
            }
            let length = u32::from_le_bytes(data.get(at + 2..at + 6)?.try_into().ok()?) as usize;
            let body = data.get(at + 6..at.checked_add(6)?.checked_add(length)?)?;
            match kind {
                1 if binary.is_empty() => clear.extend_from_slice(body),
                2 => binary.extend_from_slice(body),
                _ => {}
            }
            at += 6 + length;
        }
        return Some((clear, binary));
    }
    let start = find(data, b"eexec", 0)? + 5;
    let mut at = start;
    while data.get(at).is_some_and(|byte| byte.is_ascii_whitespace()) {
        at += 1;
    }
    let clear = data[..start].iter().copied().chain(*b"\n").collect();
    let body = &data[at..];
    if body.get(..4)?.iter().all(u8::is_ascii_hexdigit) {
        let digits: Vec<u8> = body
            .iter()
            .take_while(|byte| byte.is_ascii_hexdigit() || byte.is_ascii_whitespace())
            .filter_map(|&byte| (byte as char).to_digit(16).map(|digit| digit as u8))
            .collect();
        Some((
            clear,
            digits
                .chunks_exact(2)
                .map(|pair| pair[0] << 4 | pair[1])
                .collect(),
        ))
    } else {
        Some((clear, body.to_vec()))
    }
}

fn find(data: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    data.get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| at + from)
}

/// A reader for PostScript tokens.
struct Tokens<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Tokens<'a> {
    fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at }
    }

    fn next(&mut self) -> Option<&'a str> {
        let special = |byte: u8| b"()<>[]{}/%".contains(&byte);
        loop {
            while self.data.get(self.at)?.is_ascii_whitespace() || self.data[self.at] == 0 {
                self.at += 1;
            }
            if self.data[self.at] != b'%' {
                break;
            }
            while !matches!(self.data.get(self.at)?, b'\n' | b'\r') {
                self.at += 1;
            }
        }
        let start = self.at;
        let first = self.data[start];
        self.at += 1;
        if first == b'(' {
            let mut depth = 1;
            while depth > 0 {
                match self.data.get(self.at)? {
                    b'\\' => self.at += 1,
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                self.at += 1;
            }
        } else if !special(first) || first == b'/' {
            while let Some(&byte) = self.data.get(self.at)
                && !byte.is_ascii_whitespace()
                && !special(byte)
            {
                self.at += 1;
            }
        }
        std::str::from_utf8(&self.data[start..self.at.min(self.data.len())])
            .ok()
            .or(Some("?"))
    }
}

fn numbers_after<const N: usize>(clear: &[u8], key: &[u8]) -> Option<[f64; N]> {
    let mut tokens = Tokens::new(clear, find(clear, key, 0)? + key.len());
    let mut out = [0.0; N];
    if N > 1 {
        tokens.next()?;
    }
    for slot in &mut out {
        *slot = tokens.next()?.parse().ok()?;
    }
    Some(out)
}

impl Type1Font {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let (clear, binary) = split_segments(data)?;
        let private = decrypt(&binary, EEXEC_KEY).split_off(4.min(binary.len()));
        let mut len_iv = 4;
        if let Some(at) = find(&private, b"/lenIV", 0) {
            len_iv = Tokens::new(&private, at + 6).next()?.parse().ok()?;
        }

        // `/CharStrings` can also stand in a comment-like alternative of
        // hybrid fonts; the last one with glyphs is the real one.
        let chars_at = find(&private, b"/CharStrings", 0)?;
        let mut subrs = Vec::new();
        let (mut rd, mut np) = (String::from("RD"), String::from("NP"));
        let mut head_end = chars_at;
        let mut middle_start = chars_at;
        if let Some(at) = find(&private, b"/Subrs", 0).filter(|&at| at < chars_at) {
            head_end = at;
            let mut tokens = Tokens::new(&private, at + 6);
            let count: usize = tokens.next()?.parse().ok()?;
            subrs.resize(count.min(65536), Vec::new());
            tokens.next()?; // array
            middle_start = tokens.at;
            loop {
                if tokens.next()? != "dup" {
                    break;
                }
                let index: usize = tokens.next()?.parse().ok()?;
                let length: usize = tokens.next()?.parse().ok()?;
                rd = tokens.next()?.to_owned();
                let start = tokens.at + 1;
                let body = private.get(start..start.checked_add(length)?)?;
                *subrs.get_mut(index)? = body.to_vec();
                tokens.at = start + length;
                np = tokens.next()?.to_owned();
                if np == "noaccess" {
                    np = format!("noaccess {}", tokens.next()?);
                }
                middle_start = tokens.at;
            }
        }

        let mut tokens = Tokens::new(&private, chars_at + 12);
        tokens.next()?; // number of glyphs
        while tokens.next()? != "begin" {}
        let glyphs_start = tokens.at;
        let mut glyphs = BTreeMap::new();
        let mut nd = String::from("ND");
        let mut tail_start = tokens.at;
        loop {
            let token = tokens.next()?;
            if token == "end" {
                break;
            }
            let Some(name) = token.strip_prefix('/') else {
                continue;
            };
            let name = name.to_owned();
            let length: usize = tokens.next()?.parse().ok()?;
            rd = tokens.next()?.to_owned();
            let start = tokens.at + 1;
            let body = private.get(start..start.checked_add(length)?)?;
            tokens.at = start + length;
            nd = tokens.next()?.to_owned();
            if nd == "noaccess" {
                nd = format!("noaccess {}", tokens.next()?);
            }
            glyphs.entry(name).or_insert_with(|| body.to_vec());
            tail_start = tokens.at;
        }

        // The middle part ends before the glyph count, which a subset changes.
        let middle = private[middle_start.min(chars_at)..chars_at].to_vec();
        let between = private[chars_at..glyphs_start].to_vec();
        let mut private_middle = middle;
        private_middle.extend_from_slice(&between);

        let text = String::from_utf8_lossy(&clear);
        let word_after = |key: &str| -> Option<String> {
            let at = text.find(key)? + key.len();
            text[at..].split_whitespace().next().map(str::to_owned)
        };
        let font_name = word_after("/FontName")?.trim_start_matches('/').to_owned();
        Some(Self {
            encoding: parse_encoding(&clear),
            font_name,
            font_matrix: numbers_after(&clear, b"/FontMatrix")
                .unwrap_or([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]),
            font_bbox: numbers_after(&clear, b"/FontBBox").unwrap_or([0.0; 4]),
            italic_angle: numbers_after::<1>(&clear, b"/ItalicAngle").map_or(0.0, |v| v[0]),
            is_fixed_pitch: word_after("/isFixedPitch").as_deref() == Some("true"),
            private_head: private[..head_end].to_vec(),
            private_middle,
            private_tail: private[tail_start..].to_vec(),
            clear,
            len_iv,
            rd,
            np,
            nd,
            subrs,
            glyphs,
        })
    }

    pub fn has_glyph(&self, name: &str) -> bool {
        self.glyphs.contains_key(name)
    }

    pub fn glyph_names(&self) -> impl Iterator<Item = &str> {
        self.glyphs.keys().map(String::as_str)
    }

    /// `StdVW` of the private dictionary, for the font descriptor.
    pub fn stem_v(&self) -> Option<f64> {
        // A commented-out example of this key is common in space fonts.
        let mut tokens = Tokens::new(&self.private_head, 0);
        while tokens.next()? != "/StdVW" {}
        match tokens.next()? {
            "[" | "{" => tokens.next()?.parse().ok(),
            _ => None,
        }
    }

    fn plain_charstring(&self, data: &[u8]) -> Vec<u8> {
        if self.len_iv < 0 {
            return data.to_vec();
        }
        let mut plain = decrypt(data, CHARSTRING_KEY);
        plain.drain(..(self.len_iv as usize).min(plain.len()));
        plain
    }

    fn sealed_charstring(&self, plain: &[u8]) -> Vec<u8> {
        if self.len_iv < 0 {
            return plain.to_vec();
        }
        let mut data = vec![0; self.len_iv as usize];
        data.extend_from_slice(plain);
        encrypt(&data, CHARSTRING_KEY)
    }

    /// Builds a font program with only the given glyphs and `.notdef`.
    pub fn subset(&self, tag: &str, used: &BTreeSet<String>) -> Type1Subset {
        let mut wanted: BTreeSet<&str> = used.iter().map(String::as_str).collect();
        wanted.insert(".notdef");
        let mut used_subrs: BTreeSet<usize> = (0..5).collect();
        let mut queue: Vec<&str> = wanted.iter().copied().collect();
        while let Some(name) = queue.pop() {
            let Some(data) = self.glyphs.get(name) else {
                continue;
            };
            let mut accents = Vec::new();
            let code = self.plain_charstring(data);
            self.collect_uses(&code, &mut Vec::new(), &mut used_subrs, &mut accents, 0);
            for code in accents {
                if let Some(part) = standard_encoding(code)
                    && wanted.insert(part)
                {
                    queue.push(part);
                }
            }
        }

        let mut clear = self.subset_clear_text(tag, &wanted);
        let mut private = vec![0; 4];
        private.extend_from_slice(&self.private_head);
        if !self.subrs.is_empty() {
            private.extend_from_slice(format!("/Subrs {} array\n", self.subrs.len()).as_bytes());
            let stub = self.sealed_charstring(&[11]);
            for (index, data) in self.subrs.iter().enumerate() {
                let data = if used_subrs.contains(&index) {
                    data
                } else {
                    &stub
                };
                private.extend_from_slice(
                    format!("dup {index} {} {} ", data.len(), self.rd).as_bytes(),
                );
                private.extend_from_slice(data);
                private.extend_from_slice(format!(" {}\n", self.np).as_bytes());
            }
        }
        let kept: Vec<_> = self
            .glyphs
            .iter()
            .filter(|(name, _)| wanted.contains(name.as_str()))
            .collect();
        private.extend_from_slice(&self.middle_with_count(kept.len()));
        private.push(b'\n');
        for (name, data) in kept {
            private.extend_from_slice(format!("/{name} {} {} ", data.len(), self.rd).as_bytes());
            private.extend_from_slice(data);
            private.extend_from_slice(format!(" {}\n", self.nd).as_bytes());
        }
        private.extend_from_slice(&self.private_tail);

        let length1 = clear.len();
        let sealed = encrypt(&private, EEXEC_KEY);
        let length2 = sealed.len();
        clear.extend_from_slice(&sealed);
        Type1Subset {
            data: clear,
            length1,
            length2,
            length3: 0,
        }
    }

    /// Replaces the glyph count after `/CharStrings`.
    fn middle_with_count(&self, count: usize) -> Vec<u8> {
        let middle = &self.private_middle;
        let Some(at) = find(middle, b"/CharStrings", 0) else {
            return middle.clone();
        };
        let mut tokens = Tokens::new(middle, at + 12);
        tokens.next();
        let mut out = middle[..at + 12].to_vec();
        out.extend_from_slice(format!(" {count}").as_bytes());
        out.extend_from_slice(&middle[tokens.at..]);
        out
    }

    fn subset_clear_text(&self, tag: &str, wanted: &BTreeSet<&str>) -> Vec<u8> {
        let mut clear = self.clear.clone();
        if let Some((start, end)) = encoding_range(&clear) {
            let mut text =
                String::from("/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\n");
            for (code, name) in self.encoding.iter().enumerate() {
                if let Some(name) = name.as_deref().filter(|name| wanted.contains(name)) {
                    let _ = writeln!(text, "dup {code} /{name} put");
                }
            }
            text.push_str("readonly def");
            clear.splice(start..end, text.into_bytes());
        }
        let old = format!("/{}", self.font_name);
        if !tag.is_empty()
            && let Some(at) = find(&clear, b"/FontName", 0)
            && let Some(name) = find(&clear, old.as_bytes(), at)
        {
            clear.splice(name + 1..name + 1, format!("{tag}+").into_bytes());
        }
        clear
    }

    /// Finds the subroutines and accent parts that a charstring uses.
    fn collect_uses(
        &self,
        code: &[u8],
        stack: &mut Vec<i32>,
        subrs: &mut BTreeSet<usize>,
        accents: &mut Vec<u8>,
        depth: usize,
    ) {
        let mut returned = Vec::new();
        let mut at = 0;
        while at < code.len() {
            let byte = code[at];
            at += 1;
            match byte {
                32..=246 => stack.push(i32::from(byte) - 139),
                247..=250 => {
                    let low = i32::from(code.get(at).copied().unwrap_or(0));
                    stack.push((i32::from(byte) - 247) * 256 + low + 108);
                    at += 1;
                }
                251..=254 => {
                    let low = i32::from(code.get(at).copied().unwrap_or(0));
                    stack.push(-(i32::from(byte) - 251) * 256 - low - 108);
                    at += 1;
                }
                255 => {
                    let mut value = [0; 4];
                    for (slot, &byte) in value.iter_mut().zip(code.get(at..).unwrap_or(&[])) {
                        *slot = byte;
                    }
                    stack.push(i32::from_be_bytes(value));
                    at += 4;
                }
                10 => {
                    if let Some(index) = stack.pop().and_then(|index| usize::try_from(index).ok())
                        && index < self.subrs.len()
                        && depth < 12
                    {
                        subrs.insert(index);
                        let body = self.plain_charstring(&self.subrs[index]);
                        self.collect_uses(&body, stack, subrs, accents, depth + 1);
                    }
                }
                12 => {
                    let escape = code.get(at).copied().unwrap_or(0);
                    at += 1;
                    match escape {
                        6 if stack.len() >= 2 => {
                            accents.push(stack[stack.len() - 2] as u8);
                            accents.push(stack[stack.len() - 1] as u8);
                            stack.clear();
                        }
                        12 if stack.len() >= 2 => {
                            let divisor = stack.pop().unwrap_or(1);
                            let value = stack.pop().unwrap_or(0);
                            stack.push(value / divisor.max(1));
                        }
                        // The arguments of an "other subroutine" can be a
                        // subroutine number that `pop` puts back.
                        16 => {
                            stack.pop();
                            let count = stack.pop().unwrap_or(0).max(0) as usize;
                            let from = stack.len().saturating_sub(count);
                            returned = stack.split_off(from);
                            returned.reverse();
                        }
                        17 => stack.push(returned.pop().unwrap_or(3)),
                        _ => stack.clear(),
                    }
                }
                11 => return,
                _ => stack.clear(),
            }
        }
    }

    /// The outline of a glyph in glyph space, before the font matrix.
    pub fn outline(&self, name: &str) -> Option<Outline> {
        let mut run = Interpreter::new(self);
        run.glyph(name, 0)?;
        run.out.close();
        Some(run.out)
    }
}

fn encoding_range(clear: &[u8]) -> Option<(usize, usize)> {
    let start = find(clear, b"/Encoding", 0)?;
    let mut tokens = Tokens::new(clear, start + 9);
    if tokens.next()? == "StandardEncoding" {
        return None;
    }
    while let Some(token) = tokens.next() {
        if token == "def" {
            return Some((start, tokens.at));
        }
    }
    None
}

fn parse_encoding(clear: &[u8]) -> Vec<Option<String>> {
    let mut encoding = vec![None; 256];
    let Some((start, end)) = encoding_range(clear) else {
        for (code, slot) in encoding.iter_mut().enumerate() {
            *slot = standard_encoding(code as u8).map(str::to_owned);
        }
        return encoding;
    };
    let mut tokens = Tokens::new(&clear[..end], start + 9);
    let mut last = ["", "", ""];
    while let Some(token) = tokens.next() {
        if token == "put"
            && last[0] == "dup"
            && let Some(name) = last[2].strip_prefix('/')
        {
            let code = match last[1].strip_prefix("8#") {
                Some(octal) => usize::from_str_radix(octal, 8).ok(),
                None => last[1].parse().ok(),
            };
            if let Some(slot) = code.and_then(|code| encoding.get_mut(code)) {
                *slot = Some(name.to_owned()).filter(|name| name != ".notdef");
            }
        }
        last = [last[1], last[2], token];
    }
    encoding
}

/// One step of a glyph outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathOp {
    Move(f64, f64),
    Line(f64, f64),
    Curve([f64; 6]),
    Close,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outline {
    pub ops: Vec<PathOp>,
    pub width: f64,
    open: bool,
}

impl Outline {
    fn close(&mut self) {
        if std::mem::take(&mut self.open) {
            self.ops.push(PathOp::Close);
        }
    }
}

struct Interpreter<'a> {
    font: &'a Type1Font,
    out: Outline,
    x: f64,
    y: f64,
    stack: Vec<f64>,
    ps_stack: Vec<f64>,
    flex: Option<Vec<(f64, f64)>>,
}

impl<'a> Interpreter<'a> {
    fn new(font: &'a Type1Font) -> Self {
        Self {
            font,
            out: Outline::default(),
            x: 0.0,
            y: 0.0,
            stack: Vec::new(),
            ps_stack: Vec::new(),
            flex: None,
        }
    }

    fn glyph(&mut self, name: &str, depth: usize) -> Option<()> {
        let code = self.font.plain_charstring(self.font.glyphs.get(name)?);
        self.run(&code, depth)?;
        Some(())
    }

    fn arg(&self, index: usize) -> f64 {
        self.stack.get(index).copied().unwrap_or(0.0)
    }

    fn move_by(&mut self, dx: f64, dy: f64) {
        self.x += dx;
        self.y += dy;
        if let Some(points) = &mut self.flex {
            points.push((self.x, self.y));
        } else {
            self.out.close();
            self.out.ops.push(PathOp::Move(self.x, self.y));
            self.out.open = true;
        }
    }

    fn line_by(&mut self, dx: f64, dy: f64) {
        self.x += dx;
        self.y += dy;
        self.out.ops.push(PathOp::Line(self.x, self.y));
    }

    fn curve_by(&mut self, d: [f64; 6]) {
        let (x1, y1) = (self.x + d[0], self.y + d[1]);
        let (x2, y2) = (x1 + d[2], y1 + d[3]);
        self.x = x2 + d[4];
        self.y = y2 + d[5];
        self.out
            .ops
            .push(PathOp::Curve([x1, y1, x2, y2, self.x, self.y]));
    }

    /// Runs a charstring. The result says whether the glyph has ended.
    fn run(&mut self, code: &[u8], depth: usize) -> Option<bool> {
        if depth > 12 {
            return None;
        }
        let mut at = 0;
        while at < code.len() {
            let byte = code[at];
            at += 1;
            match byte {
                32..=246 => self.stack.push(f64::from(byte) - 139.0),
                247..=250 => {
                    let low = f64::from(*code.get(at)?);
                    self.stack
                        .push((f64::from(byte) - 247.0) * 256.0 + low + 108.0);
                    at += 1;
                }
                251..=254 => {
                    let low = f64::from(*code.get(at)?);
                    self.stack
                        .push(-(f64::from(byte) - 251.0) * 256.0 - low - 108.0);
                    at += 1;
                }
                255 => {
                    let value = i32::from_be_bytes(code.get(at..at + 4)?.try_into().ok()?);
                    self.stack.push(f64::from(value));
                    at += 4;
                }
                10 => {
                    let index = self.stack.pop()? as usize;
                    let body = self.font.plain_charstring(self.font.subrs.get(index)?);
                    if self.run(&body, depth + 1)? {
                        return Some(true);
                    }
                }
                11 => return Some(false),
                14 => return Some(true),
                12 => {
                    let escape = *code.get(at)?;
                    at += 1;
                    if self.escape(escape, depth)? {
                        return Some(true);
                    }
                }
                _ => {
                    self.operator(byte);
                    self.stack.clear();
                }
            }
        }
        Some(false)
    }

    fn operator(&mut self, byte: u8) {
        let a: [f64; 6] = std::array::from_fn(|index| self.arg(index));
        match byte {
            4 => self.move_by(0.0, a[0]),
            5 => self.line_by(a[0], a[1]),
            6 => self.line_by(a[0], 0.0),
            7 => self.line_by(0.0, a[0]),
            8 => self.curve_by(a),
            9 => self.out.close(),
            13 => {
                self.x = a[0];
                self.y = 0.0;
                self.out.width = a[1];
            }
            21 => self.move_by(a[0], a[1]),
            22 => self.move_by(a[0], 0.0),
            30 => self.curve_by([0.0, a[0], a[1], a[2], a[3], 0.0]),
            31 => self.curve_by([a[0], 0.0, a[1], a[2], 0.0, a[3]]),
            _ => {}
        }
    }

    fn escape(&mut self, escape: u8, depth: usize) -> Option<bool> {
        match escape {
            6 => {
                let [asb, adx, ady, base, accent] = std::array::from_fn(|index| self.arg(index));
                self.stack.clear();
                let (width, origin) = (self.out.width, self.x);
                self.glyph(standard_encoding(base as u8)?, depth + 1)?;
                self.out.close();
                let mark = self.out.ops.len();
                self.stack.clear();
                self.glyph(standard_encoding(accent as u8)?, depth + 1)?;
                self.out.close();
                let shift = origin - asb + adx;
                for op in &mut self.out.ops[mark..] {
                    match op {
                        PathOp::Move(x, y) | PathOp::Line(x, y) => {
                            *x += shift;
                            *y += ady;
                        }
                        PathOp::Curve(p) => {
                            for pair in p.chunks_exact_mut(2) {
                                pair[0] += shift;
                                pair[1] += ady;
                            }
                        }
                        PathOp::Close => {}
                    }
                }
                self.out.width = width;
                return Some(true);
            }
            7 => {
                self.x = self.arg(0);
                self.y = self.arg(1);
                self.out.width = self.arg(2);
                self.stack.clear();
            }
            12 => {
                let divisor = self.stack.pop()?;
                let value = self.stack.pop()?;
                self.stack.push(value / divisor);
            }
            16 => {
                let which = self.stack.pop()? as i32;
                let count = self.stack.pop()? as usize;
                let from = self.stack.len().checked_sub(count)?;
                let args = self.stack.split_off(from);
                match which {
                    1 => self.flex = Some(Vec::new()),
                    2 => {}
                    0 => {
                        let points = self.flex.take()?;
                        if points.len() >= 7 {
                            for start in [1, 4] {
                                let p = &points[start..start + 3];
                                self.out.ops.push(PathOp::Curve([
                                    p[0].0, p[0].1, p[1].0, p[1].1, p[2].0, p[2].1,
                                ]));
                            }
                        }
                        self.ps_stack = vec![self.y, self.x];
                    }
                    3 => self.ps_stack = vec![3.0],
                    _ => self.ps_stack = args.into_iter().rev().collect(),
                }
            }
            17 => {
                let value = self.ps_stack.pop().unwrap_or(0.0);
                self.stack.push(value);
            }
            33 => {
                self.x = self.arg(0);
                self.y = self.arg(1);
                self.stack.clear();
            }
            _ => self.stack.clear(),
        }
        Some(false)
    }
}

/// Adobe StandardEncoding.
pub fn standard_encoding(code: u8) -> Option<&'static str> {
    const LOW: &str = "space exclam quotedbl numbersign dollar percent ampersand quoteright \
        parenleft parenright asterisk plus comma hyphen period slash zero one two three four five \
        six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K \
        L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore \
        quoteleft a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright \
        asciitilde";
    const HIGH: &[(u8, &str)] = &[
        (161, "exclamdown"),
        (162, "cent"),
        (163, "sterling"),
        (164, "fraction"),
        (165, "yen"),
        (166, "florin"),
        (167, "section"),
        (168, "currency"),
        (169, "quotesingle"),
        (170, "quotedblleft"),
        (171, "guillemotleft"),
        (172, "guilsinglleft"),
        (173, "guilsinglright"),
        (174, "fi"),
        (175, "fl"),
        (177, "endash"),
        (178, "dagger"),
        (179, "daggerdbl"),
        (180, "periodcentered"),
        (182, "paragraph"),
        (183, "bullet"),
        (184, "quotesinglbase"),
        (185, "quotedblbase"),
        (186, "quotedblright"),
        (187, "guillemotright"),
        (188, "ellipsis"),
        (189, "perthousand"),
        (191, "questiondown"),
        (193, "grave"),
        (194, "acute"),
        (195, "circumflex"),
        (196, "tilde"),
        (197, "macron"),
        (198, "breve"),
        (199, "dotaccent"),
        (200, "dieresis"),
        (202, "ring"),
        (203, "cedilla"),
        (205, "hungarumlaut"),
        (206, "ogonek"),
        (207, "caron"),
        (208, "emdash"),
        (225, "AE"),
        (227, "ordfeminine"),
        (232, "Lslash"),
        (233, "Oslash"),
        (234, "OE"),
        (235, "ordmasculine"),
        (241, "ae"),
        (245, "dotlessi"),
        (248, "lslash"),
        (249, "oslash"),
        (250, "oe"),
        (251, "germandbls"),
    ];
    if (32..127).contains(&code) {
        return LOW.split_ascii_whitespace().nth(usize::from(code) - 32);
    }
    HIGH.iter()
        .find(|entry| entry.0 == code)
        .map(|entry| entry.1)
}

/// An encoding vector from a `.enc` file.
pub fn parse_encoding_file(data: &[u8]) -> Vec<Option<String>> {
    let mut tokens = Tokens::new(data, 0);
    let mut names = Vec::new();
    while let Some(token) = tokens.next() {
        if token == "[" {
            break;
        }
    }
    while let Some(token) = tokens.next() {
        if token == "]" || names.len() == 256 {
            break;
        }
        if let Some(name) = token.strip_prefix('/') {
            names.push(Some(name.to_owned()).filter(|name| name != ".notdef"));
        }
    }
    names.resize(256, None);
    names
}

/// A tag for a subset, derived from its contents so that output is stable.
pub fn subset_tag(font_name: &str, used: &BTreeSet<String>) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in font_name
        .bytes()
        .chain(used.iter().flat_map(|name| name.bytes().chain([0])))
    {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    (0..6)
        .map(|_| {
            let letter = (b'A' + (hash % 26) as u8) as char;
            hash /= 26;
            letter
        })
        .collect()
}

/// Fonts by file name, so that each is parsed once.
pub type FontCache = HashMap<String, Option<std::sync::Arc<Type1Font>>>;

#[cfg(test)]
mod tests {
    use super::*;

    const CMR10: &[u8] = include_bytes!("../../../tex-fonts/assets/classic/type1/cmr10.pfb");

    #[test]
    fn a_commented_stem_width_is_not_a_font_metric() {
        let mut font = Type1Font::parse(CMR10).unwrap();
        font.private_head = b"% sample /StdVW[42]def\n".to_vec();
        assert_eq!(font.stem_v(), None);
        font.private_head.extend_from_slice(b"/StdVW [55] def");
        assert_eq!(font.stem_v(), Some(55.0));
    }

    #[test]
    fn a_subset_parses_again_and_keeps_the_outlines() {
        let font = Type1Font::parse(CMR10).unwrap();
        assert_eq!(font.font_name, "CMR10");
        assert_eq!(font.encoding[usize::from(b'A')].as_deref(), Some("A"));
        assert_eq!(font.encoding[12].as_deref(), Some("fi"));
        let used: BTreeSet<String> = ["A", "fi", "g"].map(str::to_owned).into();
        let subset = font.subset("ABCDEF", &used);
        assert!(subset.data.len() < CMR10.len() / 3);
        assert_eq!(subset.length1 + subset.length2, subset.data.len());

        let again = Type1Font::parse(&subset.data).unwrap();
        assert_eq!(again.font_name, "ABCDEF+CMR10");
        assert_eq!(
            again.glyph_names().collect::<Vec<_>>(),
            [".notdef", "A", "fi", "g"]
        );
        for name in &used {
            assert_eq!(again.outline(name), font.outline(name), "{name}");
        }
        assert_eq!(again.encoding[usize::from(b'B')], None);
    }

    #[test]
    fn outlines_have_the_metrics_of_the_font() {
        let font = Type1Font::parse(CMR10).unwrap();
        let outline = font.outline("A").unwrap();
        assert_eq!(outline.width, 750.0);
        assert!(matches!(outline.ops[0], PathOp::Move(..)));
        assert_eq!(outline.ops.last(), Some(&PathOp::Close));
        let top = outline
            .ops
            .iter()
            .map(|op| match op {
                PathOp::Move(_, y) | PathOp::Line(_, y) => *y,
                PathOp::Curve(p) => p[5],
                PathOp::Close => 0.0,
            })
            .fold(0.0, f64::max);
        assert!((700.0..730.0).contains(&top), "{top}");
    }

    #[test]
    fn encoding_files_are_read() {
        let names = parse_encoding_file(b"% c\n/Test [\n/.notdef /A % x /B\n/fi ] def\n");
        assert_eq!(names[0], None);
        assert_eq!(names[1].as_deref(), Some("A"));
        assert_eq!(names[2].as_deref(), Some("fi"));
        assert_eq!(names.len(), 256);
        assert_eq!(standard_encoding(b'a'), Some("a"));
        assert_eq!(standard_encoding(174), Some("fi"));
    }

    #[test]
    fn eexec_round_trip() {
        let plain = b"some text".to_vec();
        assert_eq!(decrypt(&encrypt(&plain, EEXEC_KEY), EEXEC_KEY), plain);
    }
}
