//! Byte strings and numeric conversions for TeX's Lua packages.
//! String indexes are one-based byte positions, including for UTF-8 text.
use piccolo::{Callback, CallbackReturn, Context, Error, Lua, Stack, Table, Value};
use std::borrow::Cow;

mod strings;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_ITEMS: usize = 16_384;

fn error<'gc>(ctx: Context<'gc>, text: &'static str) -> Error<'gc> {
    Error::from(Value::String(ctx.intern_static(text.as_bytes())))
}

fn integer<'gc>(ctx: Context<'gc>, v: Value<'gc>) -> Result<i64, Error<'gc>> {
    match v {
        Value::String(s) => number(s.as_bytes(), None),
        other => other,
    }
    .to_integer()
    .ok_or_else(|| error(ctx, "expected an integer"))
}

fn index<'gc>(ctx: Context<'gc>, v: Value<'gc>, default: i64) -> Result<i64, Error<'gc>> {
    if v.is_nil() {
        Ok(default)
    } else {
        integer(ctx, v)
    }
}

fn bytes<'gc>(ctx: Context<'gc>, v: Value<'gc>) -> Result<Cow<'gc, [u8]>, Error<'gc>> {
    match v {
        Value::String(s) => Ok(Cow::Borrowed(s.as_bytes())),
        Value::Integer(n) => Ok(Cow::Owned(n.to_string().into_bytes())),
        Value::Number(n) => Ok(Cow::Owned(format!("{n:?}").into_bytes())),
        _ => Err(error(ctx, "expected a string or number")),
    }
}

fn number<'gc>(s: &[u8], base: Option<u32>) -> Value<'gc> {
    let Ok(text) = std::str::from_utf8(s) else {
        return Value::Nil;
    };
    let text = text.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if unsigned.is_empty() {
        return Value::Nil;
    }
    let (digits, radix) = if let Some(radix) = base {
        (unsigned, radix)
    } else if let Some(hex) = unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
    {
        if hex.contains(['.', 'p', 'P']) {
            if hex.ends_with(['+', '-']) {
                return Value::Nil;
            }
            return piccolo::compiler::lexer::read_hex_float(text.as_bytes())
                .map_or(Value::Nil, Value::Number);
        }
        (hex, 16)
    } else {
        if let Ok(n) = text.parse::<i64>() {
            return Value::Integer(n);
        }
        if !unsigned.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            return Value::Nil;
        }
        return text.parse().map_or(Value::Nil, Value::Number);
    };
    if digits.is_empty() {
        return Value::Nil;
    }
    // Explicit bases and hexadecimal integer literals use Lua's wrapping integer arithmetic.
    let mut n = 0i64;
    for c in digits.chars() {
        let Some(digit) = c.to_digit(radix) else {
            return Value::Nil;
        };
        n = n
            .wrapping_mul(i64::from(radix))
            .wrapping_add(i64::from(digit));
    }
    Value::Integer(if text.starts_with('-') {
        n.wrapping_neg()
    } else {
        n
    })
}

fn push<'gc>(ctx: Context<'gc>, out: &mut Vec<u8>, data: &[u8]) -> Result<(), Error<'gc>> {
    if data.len() > MAX_BYTES - out.len() {
        return Err(error(ctx, "Lua string limit exceeded"));
    }
    out.extend_from_slice(data);
    Ok(())
}

pub(super) fn install(lua: &mut Lua) {
    lua.enter(|ctx| {
        let Value::Table(string) = ctx.get_global("string") else {
            unreachable!()
        };
        let Value::Table(table) = ctx.get_global("table") else {
            unreachable!()
        };
        let utf8 = Table::new(&ctx);
        ctx.set_global("utf8", utf8).expect("static key");
        let tonumber = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
            let value = stack.get(0);
            let base = stack.get(1);
            let result = if base.is_nil() {
                match value {
                    Value::Integer(_) | Value::Number(_) => value,
                    Value::String(s) => {
                        exec.fuel().consume(s.len().min(MAX_BYTES as i64) as i32);
                        number(s.as_bytes(), None)
                    }
                    _ => Value::Nil,
                }
            } else {
                let Value::String(s) = value else {
                    return Err(error(ctx, "expected a string with explicit base"));
                };
                let base = integer(ctx, base)?;
                if !(2..=36).contains(&base) {
                    return Err(error(ctx, "base out of range"));
                }
                exec.fuel().consume(s.len().min(MAX_BYTES as i64) as i32);
                number(s.as_bytes(), Some(base as u32))
            };
            stack.replace(ctx, result);
            Ok(CallbackReturn::Return)
        });
        ctx.set_global("tonumber", tonumber).expect("static key");

        // Lua %q emits a literal which the lexer can read back, including
        // embedded NULs. Pad a decimal escape only when a digit follows.
        let quote = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
            let Value::String(s) = stack.get(0) else {
                return Err(error(ctx, "expected a string to quote"));
            };
            let data = s.as_bytes();
            if data.len() > 4 * MAX_BYTES {
                return Err(error(ctx, "Lua quoted string limit exceeded"));
            }
            exec.fuel().consume(data.len() as i32);
            let mut out = Vec::with_capacity(data.len() + 2);
            out.push(b'"');
            for (i, &b) in data.iter().enumerate() {
                match b {
                    b'"' | b'\\' | b'\n' => out.extend_from_slice(&[b'\\', b]),
                    0..=31 | 127 => {
                        out.push(b'\\');
                        if data.get(i + 1).is_some_and(u8::is_ascii_digit) {
                            out.extend_from_slice(format!("{b:03}").as_bytes());
                        } else {
                            out.extend_from_slice(b.to_string().as_bytes());
                        }
                    }
                    _ => out.push(b),
                }
                if out.len() >= 4 * MAX_BYTES {
                    return Err(error(ctx, "Lua quoted string limit exceeded"));
                }
            }
            out.push(b'"');
            stack.replace(ctx, ctx.intern(&out));
            Ok(CallbackReturn::Return)
        });
        ctx.set_global("_quote", quote).expect("static key");

        let byte = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
            let data = bytes(ctx, stack.get(0))?;
            let len = data.len() as i64;
            let pos = |n| if n < 0 { len + n + 1 } else { n };
            let i = index(ctx, stack.get(1), 1)?;
            let j = index(ctx, stack.get(2), i)?;
            let first = pos(i).max(1) - 1;
            let last = pos(j).min(len);
            stack.clear();
            if last > first {
                if last - first > MAX_ITEMS as i64 {
                    return Err(error(ctx, "too many string.byte results"));
                }
                exec.fuel().consume((last - first) as i32);
                for &b in &data[first as usize..last as usize] {
                    stack.push_back(Value::Integer(i64::from(b)));
                }
            }
            Ok(CallbackReturn::Return)
        });
        string.set(ctx, "byte", byte).expect("static key");

        strings::install(ctx, string, utf8);

        let concat = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
            let Value::Table(values) = stack.get(0) else {
                return Err(error(ctx, "expected a table"));
            };
            let separator = match stack.get(1) {
                Value::Nil => Cow::Borrowed(&[][..]),
                v => bytes(ctx, v)?,
            };
            let start = index(ctx, stack.get(2), 1)?;
            let end = index(ctx, stack.get(3), values.length())?;
            if end.saturating_sub(start) >= 65536 {
                return Err(error(ctx, "too many table.concat elements"));
            }
            // Format builders concatenate Unicode tables larger than a single
            // Lua source file. Bound bytes independently of the entry count.
            let mut out = Vec::new();
            for i in start..=end {
                let item = bytes(ctx, values.get(ctx, i))?;
                let sep = if i == start {
                    &[][..]
                } else {
                    separator.as_ref()
                };
                if item.len().saturating_add(sep.len()) > 4 * MAX_BYTES - out.len() {
                    return Err(error(ctx, "Lua table.concat result limit exceeded"));
                }
                out.extend_from_slice(sep);
                out.extend_from_slice(&item);
                exec.fuel().consume(1);
            }
            exec.fuel().consume(out.len() as i32);
            stack.replace(ctx, ctx.intern(&out));
            Ok(CallbackReturn::Return)
        });
        table.set(ctx, "concat", concat).expect("static key");
        string
            .set(
                ctx,
                "gsub",
                Callback::from_fn(&ctx, |ctx, mut exec, stack| {
                    substitute(ctx, exec.fuel(), stack)?;
                    Ok(CallbackReturn::Return)
                }),
            )
            .expect("static key");

        let matches = Callback::from_fn(&ctx, |ctx, mut exec, stack| {
            gmatch(ctx, exec.fuel(), stack)?;
            Ok(CallbackReturn::Return)
        });
        string.set(ctx, "gmatch", matches).expect("static key");

        for (name, find) in [("match", false), ("find", true)] {
            let search = Callback::from_fn(&ctx, move |ctx, mut exec, mut stack| {
                let text = bytes(ctx, stack.get(0))?;
                let pat = bytes(ctx, stack.get(1))?;
                let from = index(ctx, stack.get(2), 1)?;
                let plain = find && stack.get(3).to_bool();
                let offset = if from < 0 {
                    (text.len() as i64 + from).max(0)
                } else {
                    (from - 1).max(0)
                } as usize;
                stack.clear();
                // A line read searches for one literal byte at the cursor.
                // Avoid building a pattern table over the entire file per line.
                if plain && pat.len() == 1 {
                    if let Some(rest) = text.get(offset..) {
                        let pos = rest.iter().position(|&b| b == pat[0]);
                        exec.fuel().consume(
                            pos.map_or(rest.len(), |i| i + 1).min(i32::MAX as usize) as i32,
                        );
                        if let Some(i) = pos {
                            let hit = Value::Integer((offset + i + 1) as i64);
                            stack.push_back(hit);
                            stack.push_back(hit);
                            return Ok(CallbackReturn::Return);
                        }
                    }
                    stack.push_back(Value::Nil);
                    return Ok(CallbackReturn::Return);
                }
                let mode = if plain { Mode::Plain } else { Mode::Pattern };
                let mut pattern =
                    Pattern::compile(text, &pat, mode, exec.fuel()).map_err(|e| error(ctx, e))?;
                if let Some(hit) = pattern.search(offset) {
                    pattern.push_match(ctx, &mut stack, hit, find);
                } else {
                    stack.push_back(Value::Nil);
                }
                Ok(CallbackReturn::Return)
            });
            string.set(ctx, name, search).expect("static key");
        }
    });
}

type Parsed<T> = Result<T, &'static str>;

// Byte sets make a class test independent of the size of the bracket expression.
#[derive(Clone, Copy, Default)]
struct Set([u64; 4]);

impl Set {
    fn contains(&self, b: u8) -> bool {
        self.0[usize::from(b / 64)] & (1u64 << (b % 64)) != 0
    }

    fn insert(&mut self, b: u8) {
        self.0[usize::from(b / 64)] |= 1u64 << (b % 64);
    }

    fn escape(&mut self, c: u8) {
        if !b"acdglpsuwxz".contains(&c.to_ascii_lowercase()) {
            self.insert(c);
            return;
        }
        for b in 0..=255u8 {
            let member = match c.to_ascii_lowercase() {
                b'a' => b.is_ascii_alphabetic(),
                b'c' => b.is_ascii_control(),
                b'd' => b.is_ascii_digit(),
                b'g' => b.is_ascii_graphic(),
                b'l' => b.is_ascii_lowercase(),
                b'p' => b.is_ascii_punctuation(),
                b's' => b.is_ascii_whitespace() || b == 11,
                b'u' => b.is_ascii_uppercase(),
                b'w' => b.is_ascii_alphanumeric(),
                b'x' => b.is_ascii_hexdigit(),
                b'z' => b == 0,
                _ => unreachable!(),
            };
            if member != c.is_ascii_uppercase() {
                self.insert(b);
            }
        }
    }

    fn bracket(input: &mut &[u8]) -> Parsed<Self> {
        let mut set = Self::default();
        let inverse = input.first() == Some(&b'^');
        if inverse {
            *input = &input[1..];
        }
        let mut first = true;
        loop {
            let (&c, rest) = input.split_first().ok_or("unfinished Lua character set")?;
            *input = rest;
            if c == b']' && !first {
                break;
            }
            first = false;
            match (c, *input) {
                (b'%', [escaped, tail @ ..]) => {
                    set.escape(*escaped);
                    *input = tail;
                }
                (_, [b'-', last, tail @ ..]) if *last != b']' => {
                    for byte in c..=*last {
                        set.insert(byte);
                    }
                    *input = tail;
                }
                _ => set.insert(c),
            }
        }
        if inverse {
            set.0 = set.0.map(|word| !word);
        }
        Ok(set)
    }
}

enum Capture<'a> {
    Position(usize),
    Text(&'a [u8]),
}

enum Mode {
    Plain,
    Pattern,
    Iterator,
}

struct Pattern<T> {
    text: T,
    anchored: bool,
    // A step consumes one byte or a run of a matching byte class.
    steps: Vec<(Set, u8)>,
    captures: Vec<(usize, Option<usize>)>,
    boundary: Vec<usize>,
    valid: Vec<bool>,
}

impl<T: AsRef<[u8]>> Pattern<T> {
    fn compile(subject: T, mut input: &[u8], mode: Mode, fuel: &mut piccolo::Fuel) -> Parsed<Self> {
        let text = subject.as_ref();
        let plain = matches!(mode, Mode::Plain);
        if input.len() > MAX_ITEMS || text.len() > MAX_BYTES {
            return Err("Lua pattern input limit exceeded");
        }
        let anchored = matches!(mode, Mode::Pattern) && input.first() == Some(&b'^');
        if anchored {
            input = &input[1..];
        }
        let mut end = false;
        let mut captures = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut steps = Vec::new();
        while let Some((&c, rest)) = input.split_first() {
            input = rest;
            let mut set = Set::default();
            if plain {
                set.insert(c);
                steps.push((set, 0));
                continue;
            }
            match c {
                b'(' => {
                    if captures.len() >= 32 {
                        return Err("too many Lua captures");
                    }
                    if input.first() == Some(&b')') {
                        input = &input[1..];
                    } else {
                        open.push(captures.len());
                    }
                    captures.push((steps.len(), None));
                    continue;
                }
                b')' => {
                    let i = open.pop().ok_or("invalid Lua capture")?;
                    captures[i].1 = Some(steps.len());
                    continue;
                }
                b'$' if input.is_empty() => {
                    end = true;
                    break;
                }
                b'.' => set = Set([u64::MAX; 4]),
                b'[' => set = Set::bracket(&mut input)?,
                b'%' => {
                    let (&spec, rest) =
                        input.split_first().ok_or("unfinished Lua pattern escape")?;
                    if matches!(spec, b'b' | b'f' | b'0'..=b'9') {
                        return Err("unsupported Lua pattern escape");
                    }
                    set.escape(spec);
                    input = rest;
                }
                _ => set.insert(c),
            }
            let repeat = match input {
                [op @ (b'+' | b'*' | b'?' | b'-'), tail @ ..] => {
                    input = tail;
                    if *op == b'+' {
                        steps.push((set, 0));
                        b'*'
                    } else {
                        *op
                    }
                }
                _ => 0,
            };
            steps.push((set, repeat));
        }
        if !open.is_empty() {
            return Err("unfinished Lua capture");
        }

        // Each cell records whether the suffix of this pattern can match at
        // this byte. Fill right-to-left so repetition never recurses or retries
        // the same candidates. Cap the entire table before allocating it.
        let width = text.len() + 1;
        let cells = (steps.len() + 1)
            .checked_mul(width)
            .filter(|n| *n <= 8 * MAX_BYTES)
            .ok_or("Lua pattern comparison limit exceeded")?;
        fuel.consume(cells as i32);
        let mut valid = vec![false; cells];
        valid[steps.len() * width..].fill(!end);
        valid[cells - 1] = true;
        for (i, (set, repeat)) in steps.iter().enumerate().rev() {
            let row = i * width;
            for j in (0..width).rev() {
                let p = row + j;
                valid[p] = (*repeat != 0 && valid[p + width])
                    || (j < text.len()
                        && set.contains(text[j])
                        && (valid[p + width + 1]
                            || (matches!(repeat, b'*' | b'-') && valid[p + 1])));
            }
        }
        Ok(Self {
            text: subject,
            anchored,
            boundary: vec![0; steps.len() + 1],
            steps,
            captures,
            valid,
        })
    }

    fn search(&mut self, from: usize) -> Option<std::ops::Range<usize>> {
        let text = self.text.as_ref();
        let width = text.len() + 1;
        if from >= width {
            return None;
        }
        let until = if self.anchored { from + 1 } else { width };
        let start = (from..until).find(|&i| self.valid[i])?;
        let mut p = start;
        self.boundary[0] = p;
        // Select the greedy (or shortest) successful path and remember only
        // its boundaries. Nested captures share the same table of offsets.
        for (i, (set, repeat)) in self.steps.iter().enumerate() {
            let row = i * width;
            match repeat {
                b'*' => {
                    while p < text.len() && set.contains(text[p]) && self.valid[row + p + 1] {
                        p += 1;
                    }
                }
                b'-' => {
                    while !self.valid[row + width + p] {
                        p += 1;
                    }
                }
                b'?' => {
                    if p < text.len() && set.contains(text[p]) && self.valid[row + width + p + 1] {
                        p += 1;
                    }
                }
                _ => p += 1,
            }
            self.boundary[i + 1] = p;
        }
        Some(start..p)
    }

    fn next_match(&mut self, end: Option<usize>) -> Option<std::ops::Range<usize>> {
        if self.anchored && end.is_some() {
            return None;
        }
        let hit = self.search(end.unwrap_or(0))?;
        // Both gmatch and gsub skip an empty match at the previous end.
        if hit.is_empty() && end == Some(hit.start) {
            self.search(hit.start + 1)
        } else {
            Some(hit)
        }
    }

    fn push_match<'gc>(
        &self,
        ctx: Context<'gc>,
        stack: &mut Stack<'gc, '_>,
        hit: std::ops::Range<usize>,
        find: bool,
    ) {
        if find {
            stack.push_back(Value::Integer(hit.start as i64 + 1));
            stack.push_back(Value::Integer(hit.end as i64));
        } else if self.captures.is_empty() {
            stack.push_back(Value::String(ctx.intern(&self.text.as_ref()[hit])));
        }
        for capture in &self.captures {
            let value = match self.capture(capture) {
                Capture::Position(i) => Value::Integer(i as i64),
                Capture::Text(s) => Value::String(ctx.intern(s)),
            };
            stack.push_back(value);
        }
    }

    fn capture(&self, &(start, end): &(usize, Option<usize>)) -> Capture<'_> {
        match end {
            Some(end) => {
                Capture::Text(&self.text.as_ref()[self.boundary[start]..self.boundary[end]])
            }
            None => Capture::Position(self.boundary[start] + 1),
        }
    }
}

// Iterators can survive several VM invocations. The comparison table and
// subject are owned Rust allocations, so charge them to the Lua memory budget.
struct Matches<F: Fn()> {
    pattern: Parsed<Pattern<Vec<u8>>>,
    end: Option<usize>,
    release: F,
}

impl<F: Fn()> Drop for Matches<F> {
    fn drop(&mut self) {
        (self.release)();
    }
}

fn gmatch<'gc>(
    ctx: Context<'gc>,
    fuel: &mut piccolo::Fuel,
    mut stack: Stack<'gc, '_>,
) -> Result<(), Error<'gc>> {
    let subject = bytes(ctx, stack.get(0))?;
    let input = bytes(ctx, stack.get(1))?;
    if subject.len() > MAX_BYTES {
        return Err(error(ctx, "Lua pattern input limit exceeded"));
    }
    // Lua 5.3 treats a leading ^ as a literal here, ignores any third
    // argument and reports malformed patterns when the iterator is called.
    let pattern = Pattern::compile(subject.into_owned(), &input, Mode::Iterator, fuel);
    let retained = match &pattern {
        Ok(p) => {
            fn allocation<T>(v: &Vec<T>) -> usize {
                v.capacity() * std::mem::size_of::<T>()
            }
            allocation(&p.text)
                + allocation(&p.valid)
                + allocation(&p.boundary)
                + allocation(&p.steps)
                + allocation(&p.captures)
        }
        Err(_) => 0,
    };
    let metrics = ctx.metrics().clone();
    metrics.mark_external_allocation(retained);
    let state = std::cell::RefCell::new(Matches {
        pattern,
        end: None,
        release: move || metrics.mark_external_deallocation(retained),
    });
    let iter = Callback::from_fn(&ctx, move |ctx, mut exec, mut stack| {
        stack.clear();
        let mut state = state.borrow_mut();
        let end = state.end;
        let pattern = state.pattern.as_mut().map_err(|e| error(ctx, e))?;
        if let Some(hit) = pattern.next_match(end) {
            let next = hit.end;
            exec.fuel()
                .consume((next - end.unwrap_or(0) + pattern.steps.len()) as i32);
            pattern.push_match(ctx, &mut stack, hit, false);
            state.end = Some(next);
        } else {
            // An exhausted iterator always returns zero results.
            state.end = Some(pattern.text.len() + 1);
        }
        Ok(CallbackReturn::Return)
    });
    stack.replace(ctx, iter);
    Ok(())
}

fn substitute<'gc>(
    ctx: Context<'gc>,
    fuel: &mut piccolo::Fuel,
    mut stack: Stack<'gc, '_>,
) -> Result<(), Error<'gc>> {
    let subject = bytes(ctx, stack.get(0))?;
    let pattern = bytes(ctx, stack.get(1))?;
    let replacement = bytes(ctx, stack.get(2))?;
    let limit = index(ctx, stack.get(3), i64::MAX)?;
    let mut pattern =
        Pattern::compile(&subject, &pattern, Mode::Pattern, fuel).map_err(|e| error(ctx, e))?;
    let mut out = Vec::new();
    let (mut cursor, mut count) = (0, 0);
    while count < limit {
        let Some(hit) = pattern.next_match((count != 0).then_some(cursor)) else {
            break;
        };
        push(ctx, &mut out, &subject[cursor..hit.start])?;
        count += 1;
        let mut repl = replacement.iter();
        while let Some(&c) = repl.next() {
            if c != b'%' {
                push(ctx, &mut out, &[c])?;
                continue;
            }
            match repl.next().copied() {
                Some(b'%') => push(ctx, &mut out, b"%")?,
                Some(b'0') => push(ctx, &mut out, &subject[hit.clone()])?,
                Some(b'1') if pattern.captures.is_empty() => {
                    push(ctx, &mut out, &subject[hit.clone()])?
                }
                Some(index @ b'1'..=b'9') => {
                    let capture = pattern
                        .captures
                        .get((index - b'1') as usize)
                        .ok_or_else(|| error(ctx, "invalid Lua capture index"))?;
                    match pattern.capture(capture) {
                        Capture::Position(pos) => push(ctx, &mut out, pos.to_string().as_bytes())?,
                        Capture::Text(text) => push(ctx, &mut out, text)?,
                    }
                }
                _ => return Err(error(ctx, "invalid Lua replacement escape")),
            }
        }
        cursor = hit.end;
    }
    push(ctx, &mut out, &subject[cursor..])?;
    fuel.consume(out.len() as i32);
    stack.replace(ctx, (ctx.intern(&out), count));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::install;
    use piccolo::{Executor, Lua};

    pub(super) fn run(text: &str) {
        let mut lua = Lua::core();
        install(&mut lua);
        run_in(&mut lua, text);
    }

    fn run_in(lua: &mut Lua, text: &str) {
        let exec = lua.enter(|ctx| {
            let f = super::super::methods::load(ctx, "library", text.as_bytes()).unwrap();
            ctx.stash(Executor::start(ctx, f.into(), ()))
        });
        lua.execute::<()>(&exec).unwrap();
    }

    #[test]
    fn byte_indices_and_multiple_utf8_characters() {
        run(r#"
            local s=utf8.char(65,51452,128640,0)
            assert(s=="A주🚀\0")
            local a,b,c=s:byte(2,4)
            assert(a==236 and b==163 and c==188)
            assert(string.byte(s,-1)==0 and s:byte(-2)==128)
            assert(select('#',string.byte(s,0))==0)
            assert(select('#',s:byte(-100,-1))==9)
            assert(utf8.char()=="" and #utf8.char(55296)==3)
            assert(not pcall(utf8.char,-1) and not pcall(utf8.char,1114112))
        "#);
    }

    #[test]
    fn numbers_and_concat_ranges() {
        run(r#"
            assert(tonumber("  -42 ")==-42 and tonumber(" -FF ",16)==-255)
            assert(tonumber("+0Xab")==171 and tonumber("0x1.8p+1")==3)
            assert(tonumber("0xffffffffffffffff")==-1 and tonumber("-.5e2")==-50)
            assert(tonumber("z",36)==35 and tonumber("10110",2)==22)
            assert(tonumber("bad")==nil and tonumber("inf")==nil and tonumber("0xff",16)==nil)
            assert(tonumber("0")==0 and tonumber("")==nil and tonumber(nil)==nil)
            assert(not pcall(tonumber,"10",1) and not pcall(tonumber,15,16))
            assert(table.concat({"a",2,3,4},"/",2,3)=="2/3")
            assert(table.concat({},"/",3,1)=="")
            assert(not pcall(table.concat,{"abc",true}))
        "#);
    }

    #[test]
    fn byte_substitutions_preserve_counts_and_empty_matches() {
        run(r#"
            local s,n=("a.b.c"):gsub("%.","/")
            assert(s=="a/b/c" and n==2)
            assert(("abc"):gsub(".","<%0>",1)=="<a>bc")
            assert(("a1z"):gsub("%d","[%1%%]")=="a[1%]z")
            assert(("abc"):gsub("^.","Z")=="Zbc")
            assert(("a%b"):gsub("%%","X")=="aXb")
            assert(("abc"):gsub("$","!")=="abc!")
            local empty,c=string.gsub("ab","","-")
            assert(empty=="-a-b-" and c==3)
            assert(string.gsub("abc",".","_",0)=="abc")
            assert(not pcall(string.gsub, "x", "x", "%2"))
            assert(string.gsub("xx", "x+", "y")=="y")
        "#);
    }

    #[test]
    fn timezone_patterns_and_nested_captures() {
        run(r#"
            assert(("+0000"):match("^[+-]%d%d%d%d$")=="+0000")
            assert(("+000"):match("^[+-]%d%d%d%d$")==nil)
            assert(("x+0000"):match("^[+-]%d%d%d%d$")==nil)
            assert(("-1234"):match("^[+-]%d%d%d%d$")=="-1234")
            local sign,h,m=string.match("-1130","^([+-])(%d%d)(%d%d)$")
            assert(sign=="-" and h=="11" and m=="30")
            local tag,letter=("abc"):match("((a)bc)")
            assert(tag=="abc" and letter=="a")
            assert(("  CH-42\n"):match("^%s*([A-Z]+%-%d+)%s*$")=="CH-42")
            assert(("X"):match("[^a-z]")=="X")
        "#);
    }

    #[test]
    fn find_returns_one_based_byte_offsets_and_captures() {
        run(r#"
            local i,j,k,s=string.find("주ab.45","()([a-z]+)")
            assert(i==4 and j==5 and k==4 and s=="ab")
            local a,b=("abc.def"):find(".",2,true)
            assert(a==4 and b==4)
            assert(("abcd"):find("^b",2)==2)
            assert(("abcd"):find("c",-2)==3)
            assert(("abcd"):find("",6)==nil)
            local l,r=("abcd"):find("$")
            assert(l==5 and r==4)
            assert(("x+y"):find("+",1,true)==2)
            assert(("x[y"):find("[",1,true)==2)
            assert(not pcall(string.match,"a","["))
            assert(not pcall(string.match,"a","("))
        "#);
    }

    #[test]
    fn greedy_and_shortest_repetitions_preserve_capture_boundaries() {
        run(r#"
            local a,b=("ab:c:d"):match("^(.-):(.*)$")
            assert(a=="ab" and b=="c:d")
            local x,y=("ab:c:d"):match("^(.*):(.*)$")
            assert(x=="ab:c" and y=="d")
            assert(("123"):match("^%d+%d$")=="123")
            assert(("x"):match("^x?x$")=="x")
            assert(("a_27"):match("^[%a_][%w_]*$")=="a_27")
            local s,n=("abc"):gsub("a*","[%0]")
            assert(s=="[a]b[]c[]" and n==3)
            assert(("file-42"):gsub("(%a+)%-(%d+)","%2_%1")=="42_file")
            assert(("abc"):gsub("()%a()","[%1,%2]")=="[1,2][2,3][3,4]")
        "#);
    }

    #[test]
    fn gmatch_advances_after_empty_matches_and_exhaustion() {
        run(r##"
            local function check(s, p, ...)
                local n = select("#", ...)
                local iter = string.gmatch(s, p)
                for i=1,n do
                    assert(iter() == select(i, ...))
                end
                assert(select("#",iter()) == 0 and select("#",iter()) == 0)
            end
            check("", "", "")
            check("abc", "", "", "", "", "")
            check("ab", "()", 1, 2, 3)
            check("aab", "a*", "aa", "")
            check("aaa", "a*", "aaa")
            check("abc", "$", "")
            check("abc", "^.")
            check("^x^y", "^.", "^x", "^y")
            check("x\0y", "%z", "\0")
            local bad = string.gmatch("x", "[")
            assert(not pcall(bad))
        "##);
    }

    #[test]
    fn live_iterators_keep_their_pattern_under_the_vm_memory_limit() {
        let mut lua = Lua::core();
        install(&mut lua);
        run_in(&mut lua, "it = string.gmatch(string.rep('a', 32768), 'a')");
        lua.gc_collect();
        let live = lua.total_memory();
        run_in(&mut lua, "assert(it() == 'a'); it = nil");
        lua.gc_collect();
        // Storage includes the subject and two rows of match decisions.
        assert!(live >= lua.total_memory() + 3 * 32768);
    }

    #[test]
    fn gmatch_keeps_capture_offsets_and_independent_cursors() {
        run(r#"
            local x = ("a1 b2"):gmatch("(%a)(%d)")
            local y = string.gmatch(123, ".", 3)
            local a,b = x()
            assert(a == "a" and b == "1" and y() == "1")
            a,b = x()
            assert(a == "b" and b == "2" and y() == "2")
            assert(x() == nil and y() == "3")
            local result = ""
            for i,word,j in string.gmatch("주ab  cd","()(%a+)()") do
                result = result .. i .. word .. j
            end
            assert(result == "4ab68cd10")
        "#);
    }

    #[test]
    fn excessive_capture_lists_and_comparison_tables_are_rejected() {
        let mut fuel = piccolo::Fuel::with(1000);
        let pattern = "()".repeat(33);
        assert!(
            super::Pattern::compile(b"x", pattern.as_bytes(), super::Mode::Pattern, &mut fuel)
                .is_err()
        );
        let wide = vec![b'a'; 4096];
        assert!(super::Pattern::compile(&wide, &wide, super::Mode::Pattern, &mut fuel).is_err());
    }
}
