//! Lua 5.3 string repetition and LuaTeX's byte and UTF-8 helpers.
use super::{MAX_BYTES, MAX_ITEMS, bytes, error, index, integer};
use piccolo::{Callback, CallbackReturn, Context, Stack, Table, Value};
use std::{borrow::Cow, cell::Cell};

pub(super) fn install<'gc>(ctx: Context<'gc>, string: Table<'gc>, utf8: Table<'gc>) {
    let rep = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
        let data = bytes(ctx, stack.get(0))?;
        let n = integer(ctx, stack.get(1))?.max(0);
        let sep = match stack.get(2) {
            Value::Nil => Cow::Borrowed(&[][..]),
            v => bytes(ctx, v)?,
        };
        let n = usize::try_from(n).unwrap_or(usize::MAX);
        let size = n
            .saturating_mul(data.len())
            .saturating_add(n.saturating_sub(1).saturating_mul(sep.len()));
        if size > MAX_BYTES {
            return Err(error(ctx, "string.rep result limit exceeded"));
        }
        exec.fuel().consume(size as i32);
        let mut out = Vec::with_capacity(size);
        if size != 0 {
            for i in 0..n {
                if i != 0 {
                    out.extend_from_slice(&sep);
                }
                out.extend_from_slice(&data);
            }
        }
        stack.replace(ctx, ctx.intern(&out));
        Ok(CallbackReturn::Return)
    });
    string.set(ctx, "rep", rep).expect("static key");

    let explode = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
        let data = bytes(ctx, stack.get(0))?;
        if data.len() > MAX_BYTES {
            return Err(error(ctx, "string.explode input limit exceeded"));
        }
        exec.fuel().consume(data.len() as i32);
        // A suffix '+' collapses runs of the first separator byte,
        // including leading and trailing runs. The default is " +".
        let sep = match stack.get(1) {
            Value::Nil => Cow::Borrowed(&b" +"[..]),
            v => bytes(ctx, v)?,
        };
        let fields = Table::new(&ctx);
        let mut n = 0;
        let mut add = |part: &[u8]| {
            n += 1;
            if n > MAX_ITEMS {
                return Err(error(ctx, "too many string.explode fields"));
            }
            fields
                .set(ctx, n as i64, ctx.intern(part))
                .expect("integer key");
            Ok(())
        };
        if data.is_empty() {
            add(&[])?;
        } else if let Some(&delim) = sep.first().filter(|&&b| b != 0) {
            let collapse = sep.get(1) == Some(&b'+');
            let text = data.split(|&b| b == 0).next().unwrap();
            for part in text.split(|&b| b == delim) {
                if !collapse || !part.is_empty() {
                    add(part)?;
                }
            }
        } else {
            for part in data.chunks(1) {
                add(part)?;
            }
        }
        stack.replace(ctx, fields);
        Ok(CallbackReturn::Return)
    });
    string.set(ctx, "explode", explode).expect("static key");

    let bytetable = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
        let data = bytes(ctx, stack.get(0))?;
        if data.len() > MAX_ITEMS {
            return Err(error(ctx, "too many string.bytetable entries"));
        }
        exec.fuel().consume(data.len() as i32);
        let result = Table::new(&ctx);
        for (i, &b) in data.iter().enumerate() {
            result
                .set(ctx, i as i64 + 1, i64::from(b))
                .expect("integer key");
        }
        stack.replace(ctx, result);
        Ok(CallbackReturn::Return)
    });
    string.set(ctx, "bytetable", bytetable).expect("static key");

    for (table, name, strict) in [(utf8, "char", true), (string, "utfcharacter", false)] {
        let character = Callback::from_fn(&ctx, move |ctx, mut exec, mut stack| {
            if stack.len() > MAX_ITEMS {
                return Err(error(ctx, "too many UTF-8 values"));
            }
            let mut out = Vec::new();
            for i in 0..stack.len() {
                let arg = integer(ctx, stack.get(i));
                let n = if strict { arg? } else { arg.unwrap_or(0) };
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
                } else if strict {
                    return Err(error(ctx, "UTF-8 value out of range"));
                }
            }
            exec.fuel().consume(out.len() as i32);
            stack.replace(ctx, ctx.intern(&out));
            Ok(CallbackReturn::Return)
        });
        table.set(ctx, name, character).expect("static key");
    }

    install_utf8(ctx, utf8);

    for (name, count) in [("utfvalue", false), ("utflength", true)] {
        let values = Callback::from_fn(&ctx, move |ctx, mut exec, mut stack| {
            let text = bytes(ctx, stack.get(0)).unwrap_or_default();
            if text.len() > MAX_BYTES {
                return Err(error(ctx, "Lua UTF-8 input limit exceeded"));
            }
            exec.fuel().consume(text.len() as i32);
            stack.clear();
            let mut n = 0;
            let mut pos = 0;
            while pos < text.len() {
                let rest = &text[pos..];
                if !count && let Some(value) = decode(rest) {
                    if stack.len() >= MAX_ITEMS {
                        return Err(error(ctx, "too many string.utfvalue results"));
                    }
                    stack.push_back(Value::Integer(value));
                }
                pos += width(rest[0]);
                n += 1;
            }
            if count {
                stack.push_back(Value::Integer(n));
            }
            Ok(CallbackReturn::Return)
        });
        string.set(ctx, name, values).expect("static key");
    }

    for (name, unit, numeric) in [
        ("bytes", Unit::Byte, true),
        ("characters", Unit::Byte, false),
        ("bytepairs", Unit::Pair, true),
        ("characterpairs", Unit::Pair, false),
        ("utfvalues", Unit::Utf8, true),
        ("utfcharacters", Unit::Utf8, false),
    ] {
        let iter = Callback::from_fn(&ctx, move |ctx, _, mut stack| {
            let input = match stack.get(0) {
                Value::String(s) => s,
                v => ctx.intern(&bytes(ctx, v)?),
            };
            let pos = Cell::new(0);
            let next = Callback::from_fn_with(&ctx, input, move |s, ctx, _, mut stack| {
                stack.clear();
                let rest = &s.as_bytes()[pos.get()..];
                if !rest.is_empty() {
                    let n = advance(ctx, &mut stack, rest, unit, numeric);
                    pos.set(pos.get() + n);
                }
                Ok(CallbackReturn::Return)
            });
            stack.replace(ctx, next);
            Ok(CallbackReturn::Return)
        });
        string.set(ctx, name, iter).expect("static key");
    }
}

// Lua 5.3 accepts surrogate values, but rejects overlong encodings and
// values beyond U+10FFFF. LuaTeX's string.utfvalues has different rules.
fn strict_utf8(data: &[u8]) -> Option<(i64, usize)> {
    let first = *data.first()?;
    if first > 0xf4 {
        return None;
    }
    let n = width(first);
    let cp = decode(data)?;
    let min = [0, 0, 0x80, 0x800, 0x10000][n];
    (min..=0x10ffff).contains(&cp).then_some((cp, n))
}

fn install_utf8<'gc>(ctx: Context<'gc>, utf8: Table<'gc>) {
    for (name, count) in [("len", true), ("codepoint", false)] {
        let scan = Callback::from_fn(&ctx, move |ctx, mut exec, mut stack| {
            let data = bytes(ctx, stack.get(0))?;
            if data.len() > MAX_BYTES {
                return Err(error(ctx, "Lua UTF-8 input limit exceeded"));
            }
            let len = data.len() as i64;
            let relative = |i| if i < 0 { len + 1 + i } else { i };
            let start = index(ctx, stack.get(1), 1)?;
            let first = relative(start);
            let last = relative(index(ctx, stack.get(2), if count { -1 } else { start })?);
            if first < 1 || (count && first > len + 1) {
                return Err(error(ctx, "initial position out of string"));
            }
            if last > len {
                return Err(error(ctx, "final position out of string"));
            }
            stack.clear();
            let mut total = 0;
            let mut pos = first - 1;
            if pos < last {
                exec.fuel().consume((last - pos) as i32);
            }
            // The final index limits the start of a code point only.
            while pos < last {
                let Some((cp, n)) = strict_utf8(&data[pos as usize..]) else {
                    if count {
                        stack.replace(ctx, (Value::Nil, pos + 1));
                        return Ok(CallbackReturn::Return);
                    }
                    return Err(error(ctx, "invalid UTF-8 code"));
                };
                if !count {
                    if stack.len() >= MAX_ITEMS {
                        return Err(error(ctx, "too many utf8.codepoint results"));
                    }
                    stack.push_back(Value::Integer(cp));
                }
                pos += n as i64;
                total += 1;
            }
            if count {
                stack.replace(ctx, total);
            }
            Ok(CallbackReturn::Return)
        });
        utf8.set(ctx, name, scan).expect("static key");
    }

    // utf8.codes returns a stateless iterator, its input and the previous
    // one-based byte index. Resuming inside a character skips its tail.
    let next = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
        let data = bytes(ctx, stack.get(0))?;
        if data.len() > MAX_BYTES {
            return Err(error(ctx, "Lua UTF-8 input limit exceeded"));
        }
        let previous = integer(ctx, stack.get(1))
            .unwrap_or(0)
            .clamp(0, data.len() as i64) as usize;
        stack.clear();
        let mut pos = previous;
        if previous > 0 {
            while pos < data.len() && data[pos] & 0xc0 == 0x80 {
                pos += 1;
            }
        }
        exec.fuel().consume((pos - previous + 1) as i32);
        if pos < data.len() {
            let (cp, n) =
                strict_utf8(&data[pos..]).ok_or_else(|| error(ctx, "invalid UTF-8 code"))?;
            if data.get(pos + n).is_some_and(|b| b & 0xc0 == 0x80) {
                return Err(error(ctx, "invalid UTF-8 code"));
            }
            stack.replace(ctx, (pos as i64 + 1, cp));
        }
        Ok(CallbackReturn::Return)
    });
    let codes = Callback::from_fn_with(&ctx, next, |next, ctx, _, mut stack| {
        let input = match stack.get(0) {
            Value::String(s) => s,
            v => ctx.intern(&bytes(ctx, v)?),
        };
        if input.len() > MAX_BYTES as i64 {
            return Err(error(ctx, "Lua UTF-8 input limit exceeded"));
        }
        stack.replace(ctx, (*next, input, 0));
        Ok(CallbackReturn::Return)
    });
    utf8.set(ctx, "codes", codes).expect("static key");
}

#[derive(Clone, Copy)]
enum Unit {
    Byte,
    Pair,
    Utf8,
}

fn advance<'gc>(
    ctx: Context<'gc>,
    stack: &mut Stack<'gc, '_>,
    data: &[u8],
    unit: Unit,
    numeric: bool,
) -> usize {
    if matches!(unit, Unit::Utf8) {
        if let Some(cp) = decode(data)
            && (numeric || data[0] < 0xf8)
        {
            let n = width(data[0]);
            stack.push_back(if numeric {
                Value::Integer(cp)
            } else {
                Value::String(ctx.intern(&data[..n]))
            });
            return n;
        }
        if numeric {
            stack.push_back(Value::Integer(0xfffd));
            return 1;
        }
        stack.push_back(Value::String(ctx.intern_static("�".as_bytes())));
        if data[0] >= 0xf8 {
            return 1;
        }
        return 1 + data[1..]
            .iter()
            .take(width(data[0]) - 1)
            .take_while(|&&b| b & 0xc0 == 0x80)
            .count();
    }
    let n = if matches!(unit, Unit::Pair) { 2 } else { 1 };
    for i in 0..n {
        // The last odd byte is paired with nil or an empty string.
        stack.push_back(if numeric {
            data.get(i)
                .map_or(Value::Nil, |&b| Value::Integer(i64::from(b)))
        } else {
            Value::String(ctx.intern(data.get(i..=i).unwrap_or_default()))
        });
    }
    n.min(data.len())
}

fn width(b: u8) -> usize {
    match b {
        0..=0xbf => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        _ => 4,
    }
}

// LuaTeX's UTF helpers also accept non-scalar values (e.g. surrogates).
fn decode(data: &[u8]) -> Option<i64> {
    let first = data[0];
    if first < 0xc0 {
        return (first < 0x80).then_some(i64::from(first));
    }
    let n = width(first);
    let mut value = i64::from(first & (0x7f >> n));
    for &b in data.get(1..n)? {
        if b & 0xc0 != 0x80 {
            return None;
        }
        value = value * 64 + i64::from(b & 63);
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::super::tests::run;

    #[test]
    fn utf8_codes_returns_byte_positions_and_a_reusable_iterator() {
        run(r##"
            local text = "A주🚀\0" .. utf8.char(55296,57343,1114111)
            local positions = {1,2,5,9,10,13,16}
            local values = {65,51452,128640,0,55296,57343,1114111}
            local iter,s,pos = utf8.codes(text)
            assert(type(iter)=="function" and s==text and pos==0)
            assert(select("#",utf8.codes(text))==3 and utf8.codes("")==iter)
            local count=0
            for i,cp in utf8.codes(text) do
                count=count+1
                assert(i==positions[count] and cp==values[count])
            end
            assert(count==7 and utf8.len(text)==count)
            local i,cp=iter(s,3)
            assert(i==5 and cp==128640)
            assert(iter(s,-1)==1 and iter(s,"2")==5)
            assert(iter("다A",1)==4)
            assert(select("#",iter(s,16))==0 and select("#",iter("",0))==0)
            assert(not pcall(utf8.codes,false))
        "##);
    }

    #[test]
    fn utf8_ranges_use_inclusive_start_bytes_and_relative_indices() {
        run(r##"
            local s="A주🚀\0"
            assert(utf8.len("")==0 and utf8.len(s,10)==0 and utf8.len(s,-8,-3)==2)
            assert(utf8.len(s,2,2)==1 and utf8.len(s,2,-12)==0)
            assert(utf8.codepoint(s,-1)==0 and utf8.codepoint(s,-8)==51452)
            local a,b,c=utf8.codepoint(s,"2",5)
            assert(a==51452 and b==128640 and c==nil)
            assert(utf8.codepoint(123)==49 and utf8.len(123)==3)
            assert(utf8.codepoint(utf8.char(55296))==55296)
            assert(select("#",utf8.codepoint(s,11,2))==0)
            assert(not pcall(utf8.len,s,11) and not pcall(utf8.len,s,0))
            assert(not pcall(utf8.len,s,-10) and not pcall(utf8.len,s,1,10))
            assert(not pcall(utf8.codepoint,"") and not pcall(utf8.codepoint,s,0))
            assert(not pcall(utf8.codepoint,s,-10) and not pcall(utf8.codepoint,s,10))
            local n,at=utf8.len(s,3)
            assert(n==nil and at==3 and not pcall(utf8.codepoint,s,3))
        "##);
    }

    #[test]
    fn utf8_rejects_overlong_truncated_and_out_of_range_sequences() {
        run(r#"
            for _,bad in ipairs({"\128","\192\128","\224\159\191","\240\143\191\191",
                                "\244\144\128\128","\245\128\128\128","\255","\195","\224xy"}) do
                local text="주"..bad
                local n,at=utf8.len(text)
                assert(n==nil and at==4)
                assert(not pcall(utf8.codepoint,text,1,-1))
                local next,s,pos=utf8.codes(bad)
                assert(not pcall(next,s,pos))
            end
            local next,s,pos=utf8.codes("a\128b")
            assert(not pcall(next,s,pos))
            assert(utf8.codepoint(s)==97 and next(s,1)==3)
            assert(string.utfvalues("\255")()==65533)
        "#);
    }

    #[test]
    fn utf8_limits_input_and_result_count_separately() {
        run(r#"
            local text=string.rep("a",16385)
            assert(utf8.len(text)==16385)
            assert(not pcall(utf8.codepoint,text,1,-1))
            local large=string.rep("a",1048576).."a"
            assert(not pcall(utf8.len,large) and not pcall(utf8.codepoint,large))
            assert(not pcall(utf8.codes,large))
            local next=utf8.codes("")
            assert(not pcall(next,large,0))
        "#);
    }

    #[test]
    fn repetition_and_explode_respect_byte_separators_and_limits() {
        run(r#"
            assert(string.rep("xy", 3, ":") == "xy:xy:xy")
            assert(string.rep(12, 3, 0) == "12012012")
            assert(("a"):rep(-1) == "" and string.rep("", 123456789) == "")
            assert(not pcall(string.rep,"x",1048577))
            assert(not pcall(string.rep,"",1048578,"x"))
            assert(table.concat(string.explode("   one\ttwo  three  "),"|")=="one\ttwo|three")
            assert(table.concat(("::a::b::"):explode("::"),"|")=="||a||b||")
            assert(table.concat(("::a::b::"):explode(":+"),"|")=="a|b")
            assert(#string.explode("",",")==1 and #string.explode("   ")==0)
            assert(#string.explode("주","")==3)
            assert(not pcall(string.explode,string.rep(",",16384),","))
        "#);
    }

    #[test]
    fn byte_and_pair_iterators_preserve_nul_and_odd_tails() {
        run(r##"
            local t=string.bytetable("X\0z")
            assert(#t==3 and t[1]==88 and t[2]==0 and t[3]==122)
            local b=string.bytepairs("X\0z")
            local s=string.characterpairs("X\0z")
            local x,y=b()
            local a,c=s()
            assert(x==88 and y==0 and a=="X" and c=="\0")
            x,y=b()
            a,c=s()
            assert(x==122 and y==nil and a=="z" and c=="")
            assert(select("#",b())==0 and select("#",s())==0)
            local n = 0
            local bytes = ("주"):bytes()
            for char in string.characters("주") do
                assert(#char==1 and char:byte()==bytes())
                n=n+1
            end
            assert(n==3)
        "##);
    }

    #[test]
    fn utf_iterators_and_values_count_code_points() {
        run(r##"
            local text = string.utfcharacter(65,51452,128640,0,-1,1114112)
            assert(text=="A주🚀\0" and text:utflength()==4)
            local a,b,c,d = string.utfvalue(text)
            assert(a==65 and b==51452 and c==128640 and d==0)
            local values=text:utfvalues()
            local copy=""
            for char in string.utfcharacters(text) do
                assert(char:utfvalue()==values())
                copy=copy..char
            end
            assert(copy==text and select("#",values())==0)
            assert(select("#",string.utfvalue(""))==0)
            assert(string.utfvalue(string.utfcharacter(55296))==55296)
            assert(string.utfvalues("\255")()==65533)
            assert(string.utfcharacters("\255")()=="�")
        "##);
    }
}
