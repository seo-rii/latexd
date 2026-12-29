//! Describes a PDF file as text, so that files of different programs can be compared.
//!
//! Objects are numbered in the order in which the trailer leads to them. Contents of
//! pages and forms are run: a glyph appears with its font and its place on the page.
//! What every program does in its own way is left out: names of subsets, font files,
//! the producer and how streams are packed.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::Write as _;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use tex_engine::md5;

type Matrix = [f64; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Two numbers that differ by less are the same.
const TOLERANCE: f64 = 0.021;

fn product(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

fn number(value: f64) -> String {
    let mut text = format!("{value:.3}");
    text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    if text == "-0" { "0".into() } else { text }
}

fn numbers(values: &[f64]) -> String {
    let texts: Vec<String> = values.iter().map(|&value| number(value)).collect();
    texts.join(" ")
}

fn printable(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &byte in bytes {
        match byte {
            b' '..=b'~' => out.push(char::from(byte)),
            _ => write!(out, "\\{byte:03o}").unwrap(),
        }
    }
    out
}

/// A name without the tag of a subset.
fn base_name(name: &[u8]) -> String {
    let tagged = name.len() > 7 && name[6] == b'+' && name[..6].iter().all(u8::is_ascii_uppercase);
    printable(if tagged { &name[7..] } else { name })
}

struct Font {
    id: ObjectId,
    name: String,
    first: usize,
    widths: Vec<f64>,
}

struct Dump<'a> {
    document: &'a Document,
    numbers: HashMap<ObjectId, usize>,
    queue: VecDeque<ObjectId>,
    /// What the content streams do, by stream.
    contents: HashMap<ObjectId, Vec<String>>,
    /// Character codes on the pages, by font.
    codes: HashMap<ObjectId, BTreeSet<u8>>,
}

#[derive(Clone, Default)]
struct State {
    matrix: Matrix,
    font: Vec<u8>,
    size: f64,
}

#[derive(Debug, Clone)]
enum Token {
    Number(f64),
    Text(Vec<u8>),
    Word(Vec<u8>),
}

fn tokens(data: &[u8]) -> Vec<Token> {
    let is_space = |byte: u8| matches!(byte, 0 | 9 | 10 | 12 | 13 | 32);
    let is_delimiter = |byte: u8| b"()<>[]{}/%".contains(&byte);
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(&byte) = data.get(at) {
        let start = at;
        at += 1;
        match byte {
            _ if is_space(byte) => {}
            b'%' => {
                while data.get(at).is_some_and(|&byte| byte != b'\n') {
                    at += 1;
                }
            }
            b'(' => {
                let (mut depth, mut text) = (1, Vec::new());
                while let Some(&byte) = data.get(at) {
                    at += 1;
                    match byte {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        b'\\' => {
                            let digits = data[at..]
                                .iter()
                                .take(3)
                                .take_while(|byte| (b'0'..=b'7').contains(byte));
                            let digits: Vec<u8> = digits.copied().collect();
                            if digits.is_empty() {
                                text.extend(data.get(at));
                                at += 1;
                            } else {
                                let value = digits
                                    .iter()
                                    .fold(0, |value, digit| 8 * value + u32::from(digit - b'0'));
                                text.push(value as u8);
                                at += digits.len();
                            }
                            continue;
                        }
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                    text.push(byte);
                }
                out.push(Token::Text(text));
            }
            b'<' | b'>' if data.get(at) == Some(&byte) => {
                at += 1;
                out.push(Token::Word(vec![byte; 2]));
            }
            _ if is_delimiter(byte) && byte != b'/' => out.push(Token::Word(vec![byte])),
            _ => {
                while data
                    .get(at)
                    .is_some_and(|&byte| !is_space(byte) && !is_delimiter(byte))
                {
                    at += 1;
                }
                let word = &data[start..at];
                let value = std::str::from_utf8(word)
                    .ok()
                    .and_then(|text| text.parse().ok());
                out.push(match value {
                    Some(value) => Token::Number(value),
                    None => Token::Word(word.to_vec()),
                });
            }
        }
    }
    out
}

/// The texts in a CMap, by character code.
fn unicode_values(data: &[u8]) -> BTreeMap<u32, String> {
    let text = String::from_utf8_lossy(data);
    let mut values = BTreeMap::new();
    let mut in_range = false;
    for line in text.lines() {
        in_range = (in_range || line.contains("beginbfrange")) && !line.contains("endbfrange");
        let codes: Vec<&str> = line
            .split(['<', '>'])
            .skip(1)
            .step_by(2)
            .map(str::trim)
            .collect();
        let units = |hex: &str| -> Vec<u16> {
            let digits = hex.as_bytes().chunks(4);
            let digits = digits.filter_map(|chunk| std::str::from_utf8(chunk).ok());
            digits
                .filter_map(|chunk| u16::from_str_radix(chunk, 16).ok())
                .collect()
        };
        let code = |hex: &str| u32::from_str_radix(hex, 16).unwrap_or(0);
        match codes[..] {
            [from, to, target] if in_range => {
                for (step, code) in (code(from)..=code(to)).enumerate() {
                    let mut units = units(target);
                    if let Some(last) = units.last_mut() {
                        *last += step as u16;
                    }
                    values.insert(code, String::from_utf16_lossy(&units));
                }
            }
            [from, target] if !line.contains("range") => {
                values.insert(code(from), String::from_utf16_lossy(&units(target)));
            }
            _ => {}
        }
    }
    values
}

impl Dump<'_> {
    fn value<'b>(&'b self, dictionary: &'b Dictionary, key: &[u8]) -> Option<&'b Object> {
        let value = dictionary.get(key).ok()?;
        Some(self.document.dereference(value).ok()?.1)
    }

    fn dictionary<'b>(&'b self, dictionary: &'b Dictionary, key: &[u8]) -> Option<&'b Dictionary> {
        self.value(dictionary, key)?.as_dict().ok()
    }

    fn fonts(&self, resources: Option<&Dictionary>) -> HashMap<Vec<u8>, Font> {
        let mut fonts = HashMap::new();
        let listed = resources.and_then(|resources| self.dictionary(resources, b"Font"));
        for (key, value) in listed.into_iter().flat_map(Dictionary::iter) {
            let Ok(id) = value.as_reference() else {
                continue;
            };
            let Ok(font) = self.document.get_dictionary(id) else {
                continue;
            };
            let name = font
                .get(b"BaseFont")
                .and_then(Object::as_name)
                .map_or("Type3".into(), base_name);
            let widths = self
                .value(font, b"Widths")
                .and_then(|widths| widths.as_array().ok());
            let widths = widths.into_iter().flatten();
            // Glyphs of Type 3 fonts have their own scale.
            let scale = self.value(font, b"FontMatrix").and_then(|matrix| {
                let scale = matrix.as_array().ok()?.first()?.as_float().ok()?;
                Some(f64::from(scale))
            });
            let scale = scale.unwrap_or(0.001);
            let widths = widths.map(|width| scale * width.as_float().map_or(0.0, f64::from));
            let first = font.get(b"FirstChar").and_then(Object::as_i64);
            let font = Font {
                id,
                name,
                first: first.unwrap_or(0) as usize,
                widths: widths.collect(),
            };
            fonts.insert([b"/", &key[..]].concat(), font);
        }
        fonts
    }

    /// Runs a content stream.
    fn run(&mut self, data: &[u8], resources: Option<&Dictionary>) -> Vec<String> {
        let fonts = self.fonts(resources);
        let mut state = State {
            matrix: IDENTITY,
            ..State::default()
        };
        let (mut text, mut line) = (IDENTITY, IDENTITY);
        let mut saved = Vec::new();
        let mut out: Vec<String> = Vec::new();
        // The font and baseline of the glyphs in the last line of `out`.
        let mut open = String::new();
        let mut path: Vec<f64> = Vec::new();
        let mut thickness = 1.0;
        let mut operands: Vec<Token> = Vec::new();
        for token in tokens(data) {
            let Token::Word(word) = &token else {
                operands.push(token);
                continue;
            };
            if word.starts_with(b"/") || matches!(&word[..], b"[" | b"]" | b"<<" | b">>") {
                operands.push(token);
                continue;
            }
            let given = std::mem::take(&mut operands);
            let values: Vec<f64> = given
                .iter()
                .filter_map(|token| match token {
                    Token::Number(value) => Some(*value),
                    _ => None,
                })
                .collect();
            let six = |values: &[f64]| -> Matrix { values.try_into().unwrap_or(IDENTITY) };
            match (&word[..], &values[..]) {
                (b"BT", _) => (text, line) = (IDENTITY, IDENTITY),
                (b"ET" | b"J" | b"j" | b"M" | b"i", _) => {}
                (b"d", []) | (b"d", [_]) => {}
                (b"q", _) => saved.push(state.clone()),
                (b"Q", _) => state = saved.pop().unwrap_or(state),
                (b"cm", [_, _, _, _, _, _]) => state.matrix = product(six(&values), state.matrix),
                (b"Tf", &[size]) => {
                    if let Some(Token::Word(name)) = given.first() {
                        state.font.clone_from(name);
                    }
                    state.size = size;
                }
                (b"Td", &[x, y]) => {
                    line = product([1.0, 0.0, 0.0, 1.0, x, y], line);
                    text = line;
                }
                (b"Tm", [_, _, _, _, _, _]) => {
                    line = six(&values);
                    text = line;
                }
                (b"Tj" | b"TJ", _) => {
                    let Some(font) = fonts.get(&state.font) else {
                        continue;
                    };
                    for token in &given {
                        let codes = match token {
                            Token::Number(adjust) => {
                                let shift = -adjust / 1000.0 * state.size;
                                text = product([1.0, 0.0, 0.0, 1.0, shift, 0.0], text);
                                continue;
                            }
                            Token::Text(codes) => codes,
                            Token::Word(_) => continue,
                        };
                        for &code in codes {
                            let m = product(text, state.matrix);
                            let scale = [m[0], m[1], m[2], m[3]].map(|value| value * state.size);
                            let place = format!(
                                "  {} {} y {}:",
                                font.name,
                                if scale[1..3] == [0.0, 0.0] && scale[0] == scale[3] {
                                    number(scale[0])
                                } else {
                                    format!("[{}]", numbers(&scale))
                                },
                                number(m[5])
                            );
                            if place != open {
                                out.push(place.clone());
                                open = place;
                            }
                            let last = out.last_mut().unwrap();
                            write!(last, " {}@{}", printable(&[code]), number(m[4])).unwrap();
                            self.codes.entry(font.id).or_default().insert(code);
                            let width = usize::from(code).checked_sub(font.first);
                            let width = width.and_then(|at| font.widths.get(at)).unwrap_or(&0.0);
                            let shift = width * state.size;
                            text = product([1.0, 0.0, 0.0, 1.0, shift, 0.0], text);
                        }
                    }
                    continue;
                }
                (b"w", &[width]) => thickness = width,
                (b"m" | b"re", _) => path.clone_from(&values),
                (b"l", _) => path.extend(&values),
                (b"f" | b"S", _) if path.len() == 4 => {
                    // A thin rule is a line.
                    let [x, y, w, h] = [path[0], path[1], path[2], path[3]];
                    let (x, y, w, h) = match &word[..] {
                        b"f" => (x, y, w, h),
                        _ if y == h => (x, y - thickness / 2.0, w - x, thickness),
                        _ => (x - thickness / 2.0, y, thickness, h - y),
                    };
                    let m = state.matrix;
                    out.push(format!(
                        "  rule at {} size {}",
                        numbers(&[x * m[0] + m[4], y * m[3] + m[5]]),
                        numbers(&[w * m[0], h * m[3]])
                    ));
                }
                _ => {
                    let operands = given.iter().map(|token| match token {
                        Token::Number(value) => number(*value),
                        Token::Text(text) => format!("({})", printable(text)),
                        Token::Word(word) => printable(word),
                    });
                    let operands: Vec<String> = operands.chain([printable(word)]).collect();
                    out.push(format!(
                        "  {} in [{}]",
                        operands.join(" "),
                        numbers(&state.matrix)
                    ));
                }
            }
            if !matches!(&word[..], b"BT" | b"ET" | b"Tf" | b"Td" | b"Tm") {
                open.clear();
            }
        }
        if !operands.is_empty() {
            out.push(format!("  {} loose operands", operands.len()));
        }
        out
    }

    fn data(stream: &Stream) -> Vec<u8> {
        stream
            .decompressed_content()
            .unwrap_or_else(|_| stream.content.clone())
    }

    fn run_all(&mut self) {
        let document = self.document;
        for page in document.get_pages().into_values() {
            let Ok(page) = document.get_dictionary(page) else {
                continue;
            };
            let resources = self.dictionary(page, b"Resources").cloned();
            if let Ok(id) = page.get(b"Contents").and_then(Object::as_reference)
                && let Ok(stream) = document.get_object(id).and_then(Object::as_stream)
            {
                let lines = self.run(&Self::data(stream), resources.as_ref());
                self.contents.insert(id, lines);
            }
        }
        for (&id, object) in &document.objects {
            if let Object::Stream(stream) = object
                && stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form")
            {
                let resources = self.dictionary(&stream.dict, b"Resources").cloned();
                let lines = self.run(&Self::data(stream), resources.as_ref());
                self.contents.insert(id, lines);
            }
        }
    }

    fn show(&mut self, object: &Object) -> String {
        match object {
            Object::Reference(id) => {
                let next = self.numbers.len() + 1;
                let number = *self.numbers.entry(*id).or_insert_with(|| {
                    self.queue.push_back(*id);
                    next
                });
                format!("@{number}")
            }
            Object::Dictionary(dictionary) => self.show_dictionary(dictionary, &[]),
            Object::Stream(stream) => {
                self.show_dictionary(&stream.dict, &[b"Length", b"Filter", b"DecodeParms"])
            }
            Object::Array(items) => {
                let items: Vec<String> = items.iter().map(|item| self.show(item)).collect();
                format!("[{}]", items.join(" "))
            }
            Object::Name(name) => format!("/{}", base_name(name)),
            Object::String(text, _) => format!("({})", printable(text)),
            Object::Real(value) => number(f64::from(*value)),
            Object::Integer(value) => value.to_string(),
            Object::Boolean(value) => value.to_string(),
            Object::Null => "null".into(),
        }
    }

    fn show_dictionary(&mut self, dictionary: &Dictionary, skip: &[&[u8]]) -> String {
        let mut entries: Vec<(&Vec<u8>, &Object)> = dictionary
            .iter()
            .filter(|(key, _)| !skip.contains(&&key[..]))
            .collect();
        entries.sort_by_key(|(key, _)| *key);
        let mut out = String::from("<<");
        for (key, value) in entries {
            let value = self.show(value);
            write!(out, " /{} {value}", printable(key)).unwrap();
        }
        out + " >>"
    }
}

/// The names under which a font uses a CMap.
fn cmap_users(document: &Document) -> HashMap<ObjectId, ObjectId> {
    let fonts = document.objects.iter().filter_map(|(&id, object)| {
        let cmap = object.as_dict().ok()?.get(b"ToUnicode").ok()?;
        Some((cmap.as_reference().ok()?, id))
    });
    fonts.collect()
}

pub fn describe(pdf: &[u8]) -> Vec<String> {
    let document = match Document::load_mem(pdf) {
        Ok(document) => document,
        Err(error) => return vec![format!("not a PDF file: {error}")],
    };
    let mut dump = Dump {
        document: &document,
        numbers: HashMap::new(),
        queue: VecDeque::new(),
        contents: HashMap::new(),
        codes: HashMap::new(),
    };
    dump.run_all();
    let users = cmap_users(&document);
    let files = document.objects.values().filter_map(|object| {
        let descriptor = object.as_dict().ok()?;
        let keys = [&b"FontFile"[..], b"FontFile2", b"FontFile3"];
        let file = keys.iter().find_map(|key| descriptor.get(key).ok())?;
        file.as_reference().ok()
    });
    let files: BTreeSet<ObjectId> = files.collect();
    let info = document
        .trailer
        .get(b"Info")
        .and_then(Object::as_reference)
        .ok();
    let packing: [&[u8]; 11] = [
        b"ID",
        b"Size",
        b"Prev",
        b"XRefStm",
        b"W",
        b"Index",
        b"Type",
        b"Filter",
        b"Length",
        b"DecodeParms",
        b"Encrypt",
    ];
    let mut out = vec![format!(
        "PDF {} trailer {}",
        document.version,
        dump.show_dictionary(&document.trailer, &packing)
    )];
    while let Some(id) = dump.queue.pop_front() {
        let number = dump.numbers[&id];
        let Ok(object) = document.get_object(id) else {
            out.push(format!("@{number} is missing"));
            continue;
        };
        if files.contains(&id) {
            out.push(format!("@{number} = font file"));
            continue;
        }
        let shown = match object {
            Object::Dictionary(dictionary) if Some(id) == info => {
                dump.show_dictionary(dictionary, &[b"Producer", b"PTEX.Fullbanner"])
            }
            Object::Dictionary(dictionary) if dictionary.has(b"PTEX.Fullbanner") => {
                dump.show_dictionary(dictionary, &[b"PTEX.Fullbanner"])
            }
            _ => dump.show(object),
        };
        out.push(format!("@{number} = {shown}"));
        let Object::Stream(stream) = object else {
            continue;
        };
        let data = Dump::data(stream);
        if let Some(lines) = dump.contents.remove(&id) {
            out.extend(lines);
        } else if let Some(font) = users.get(&id) {
            let values = unicode_values(&data);
            for &code in dump.codes.get(font).into_iter().flatten() {
                let value = values
                    .get(&u32::from(code))
                    .map_or("nothing", String::as_str);
                out.push(format!("  {} is {value:?}", printable(&[code])));
            }
        } else if stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image") {
            let digest = md5::hex(&md5::md5(&data)).to_lowercase();
            out.push(format!("  {} bytes {digest}", data.len()));
        } else {
            let lines = data.split(|&byte| byte == b'\n');
            out.extend(lines.map(|line| format!("  | {}", printable(line))));
        }
    }
    out
}

/// True if two lines are equal apart from small differences of their numbers.
pub fn same_line(one: &str, two: &str) -> bool {
    if one == two {
        return true;
    }
    let split = |line: &str| -> Vec<String> {
        let mut parts = vec![String::new()];
        let mut in_number = false;
        for ch in line.chars() {
            let digit = ch.is_ascii_digit() || (in_number && ch == '.');
            if digit != in_number {
                parts.push(String::new());
                in_number = digit;
            }
            parts.last_mut().unwrap().push(ch);
        }
        parts
    };
    let (one, two) = (split(one), split(two));
    one.len() == two.len()
        && one.iter().zip(&two).all(|(x, y)| {
            x == y
                || (x.contains('.') || y.contains('.'))
                    && matches!((x.parse::<f64>(), y.parse::<f64>()),
                        (Ok(x), Ok(y)) if (x - y).abs() <= TOLERANCE)
        })
}
