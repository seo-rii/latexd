//! Byte strings and numeric conversions for TeX's Lua packages.
//! String indexes are one-based byte positions, including for UTF-8 text.
use piccolo::{Callback, CallbackReturn, Context, Error, Lua, Stack, Table, Value};
use std::borrow::Cow;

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

        let character = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
            if stack.len() > MAX_ITEMS {
                return Err(error(ctx, "too many utf8.char values"));
            }
            let mut out = Vec::new();
            for i in 0..stack.len() {
                let n = integer(ctx, stack.get(i))?;
                if (0xd800..=0xdfff).contains(&n) {
                    // Lua 5.3 accepts isolated surrogate values as three raw bytes.
                    out.extend_from_slice(&[
                        0xed,
                        0x80 | ((n >> 6) & 63) as u8,
                        0x80 | (n & 63) as u8,
                    ]);
                } else if let Ok(cp) = u32::try_from(n)
                    && let Some(ch) = char::from_u32(cp)
                {
                    out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                } else {
                    return Err(error(ctx, "UTF-8 value out of range"));
                }
            }
            exec.fuel().consume(out.len() as i32);
            stack.replace(ctx, ctx.intern(&out));
            Ok(CallbackReturn::Return)
        });
        utf8.set(ctx, "char", character).expect("static key");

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
            if end.saturating_sub(start) >= MAX_ITEMS as i64 {
                return Err(error(ctx, "too many table.concat elements"));
            }
            let mut out = Vec::new();
            for i in start..=end {
                if i != start {
                    push(ctx, &mut out, &separator)?;
                }
                push(ctx, &mut out, &bytes(ctx, values.get(ctx, i))?)?;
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
    });
}

// A fixed-width subset of Lua patterns. Unsupported pattern operations error
// instead of silently replacing the wrong text in a TeX source file.
enum Atom {
    Any,
    Byte(u8),
    Class(u8),
}
impl Atom {
    fn matches(&self, b: u8) -> bool {
        let key = match *self {
            Self::Any => return true,
            Self::Byte(c) => return b == c,
            Self::Class(c) => c,
        };
        let hit = match key.to_ascii_lowercase() {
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
        hit != key.is_ascii_uppercase()
    }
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
    if pattern.len() > MAX_ITEMS || subject.len() > MAX_BYTES {
        return Err(error(ctx, "Lua pattern input limit exceeded"));
    }
    let mut items = Vec::new();
    let mut anchored = false;
    let mut end = false;
    let mut iter = pattern.iter().copied().enumerate();
    while let Some((i, c)) = iter.next() {
        match c {
            b'^' if i == 0 => anchored = true,
            b'$' if i + 1 == pattern.len() => end = true,
            b'.' => items.push(Atom::Any),
            b'%' => {
                let (_, escaped) = iter
                    .next()
                    .ok_or_else(|| error(ctx, "unfinished Lua pattern escape"))?;
                if b"acdglpsuwxz".contains(&escaped.to_ascii_lowercase()) {
                    items.push(Atom::Class(escaped));
                } else if escaped.is_ascii_alphanumeric() {
                    return Err(error(ctx, "unsupported Lua pattern escape"));
                } else {
                    items.push(Atom::Byte(escaped));
                }
            }
            b'[' | b'(' | b')' | b'+' | b'*' | b'?' | b'-' => {
                return Err(error(
                    ctx,
                    "unsupported variable-width Lua pattern or capture",
                ));
            }
            _ => items.push(Atom::Byte(c)),
        }
    }
    let mut out = Vec::new();
    let mut offset = 0;
    let mut count = 0;
    let mut work = 0;
    while count < limit && offset + items.len() <= subject.len() {
        let next = offset + items.len();
        work += items.len() + 1;
        if work > 4 * MAX_BYTES {
            return Err(error(ctx, "Lua pattern comparison limit exceeded"));
        }
        let hit = &subject[offset..next];
        let matched = (!end || next == subject.len())
            && items
                .iter()
                .zip(hit)
                .all(|(atom, &byte)| atom.matches(byte));
        if matched {
            count += 1;
            let mut repl = replacement.iter();
            while let Some(&b) = repl.next() {
                if b == b'%' {
                    match repl.next() {
                        Some(b'0' | b'1') => push(ctx, &mut out, hit)?,
                        Some(b'%') => push(ctx, &mut out, b"%")?,
                        _ => return Err(error(ctx, "invalid Lua replacement escape")),
                    }
                } else {
                    push(ctx, &mut out, &[b])?;
                }
            }
            offset = next;
        }
        if anchored || offset == subject.len() {
            break;
        }
        // Empty patterns match once at each boundary, including after the last byte.
        if !matched || items.is_empty() {
            push(ctx, &mut out, &subject[offset..offset + 1])?;
            offset += 1;
        }
    }
    push(ctx, &mut out, &subject[offset..])?;
    fuel.consume((work + out.len()) as i32);
    stack.replace(ctx, (ctx.intern(&out), count));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::install;
    use piccolo::{Executor, Lua};

    fn run(text: &str) {
        let mut lua = Lua::core();
        install(&mut lua);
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
            assert(not pcall(string.gsub, "x", "x+", "y"))
        "#);
    }
}
