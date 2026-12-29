//! Lua 5.3 string.format. Parse the format as bytes: widths and string
//! precision count bytes, and both the arguments and result may contain NULs.
use super::{MAX_BYTES, MAX_ITEMS, Parsed, bytes, error, number};
use piccolo::meta_ops::{self, MetaResult};
use piccolo::{Callback, CallbackReturn, Context, Error, Execution, Function, Stack, Table, Value};

const LIMIT: usize = 4 * MAX_BYTES;
const TOO_LONG: &str = "Lua formatted string limit exceeded";

pub(super) fn install<'gc>(ctx: Context<'gc>, string: Table<'gc>) {
    let format = Callback::from_fn(&ctx, |ctx, exec, stack| {
        let pattern = bytes(ctx, stack.get(0))?;
        render(ctx, exec, stack, &pattern, &[])
    });
    string.set(ctx, "format", format).expect("static key");
}

fn render<'gc>(
    ctx: Context<'gc>,
    mut exec: Execution<'gc, '_>,
    mut stack: Stack<'gc, '_>,
    mut pattern: &[u8],
    prefix: &[u8],
) -> Result<CallbackReturn<'gc>, Error<'gc>> {
    if pattern.len() > LIMIT || stack.len() > MAX_ITEMS {
        return Err(error(ctx, TOO_LONG));
    }
    exec.fuel().consume((pattern.len() + prefix.len()) as i32);
    let mut out = prefix.to_vec();
    let mut arg = 1;
    // A small precision may truncate a very long %s after checking it
    // for embedded zeros. Bound input processing as well as the result.
    let mut input_left = LIMIT;
    while let Some(i) = pattern.iter().position(|&b| b == b'%') {
        if out.len() + i > LIMIT {
            return Err(error(ctx, TOO_LONG));
        }
        out.extend_from_slice(&pattern[..i]);
        let start = &pattern[i..];
        pattern = &start[1..];
        if let Some(rest) = pattern.strip_prefix(b"%") {
            pattern = rest;
            out.push(b'%');
            continue;
        }
        let field = Field::parse(&mut pattern).map_err(|e| error(ctx, e))?;
        if arg >= stack.len() {
            return Err(error(ctx, "missing format argument"));
        }
        let value = match stack.get(arg) {
            Value::String(s) => {
                let data = s.as_bytes();
                input_left = input_left
                    .checked_sub(data.len())
                    .ok_or_else(|| error(ctx, TOO_LONG))?;
                exec.fuel().consume(data.len() as i32);
                if matches!(field.op, b's' | b'q') {
                    Value::String(s)
                } else {
                    number(data, None)
                }
            }
            other => other,
        };
        arg += 1;
        match field.op {
            b's' => {
                let text = match value {
                    Value::Number(n) => {
                        let mut s = decimal(n.abs(), b'g', 14, false);
                        if n.is_finite() && !s.contains(['.', 'e']) {
                            s.push_str(".0");
                        }
                        if n.is_sign_negative() {
                            s.insert(0, '-');
                        }
                        ctx.intern(s.as_bytes())
                    }
                    _ => match meta_ops::tostring(ctx, value)? {
                        MetaResult::Value(Value::String(s)) => s,
                        MetaResult::Value(_) => return Err(error(ctx, "expected string")),
                        MetaResult::Call(call) => {
                            // Resume at this field with the result of __tostring.
                            // Preserve order and never invoke it on unused arguments.
                            let state =
                                (ctx.intern(start), ctx.intern(&out), stack[arg..].to_vec());
                            let resume = Callback::from_fn_with(
                                &ctx,
                                state,
                                |(p, out, args), ctx, exec, mut stack| {
                                    let s = stack.get(0);
                                    if !matches!(
                                        s,
                                        Value::String(_) | Value::Integer(_) | Value::Number(_)
                                    ) {
                                        return Err(error(
                                            ctx,
                                            "expected __tostring to return a string",
                                        ));
                                    }
                                    stack.replace(ctx, (*p, s));
                                    stack.extend(args.iter().copied());
                                    render(ctx, exec, stack, p.as_bytes(), out.as_bytes())
                                },
                            );
                            stack.replace(ctx, call.args[0]);
                            return Ok(CallbackReturn::Call {
                                function: Function::compose(&ctx, [call.function, resume.into()]),
                                then: None,
                            });
                        }
                    },
                };
                let data = text.as_bytes();
                if data.len() > LIMIT {
                    return Err(error(ctx, TOO_LONG));
                }
                if field.modified() && data.contains(&0) {
                    return Err(error(ctx, "formatted string contains zeros"));
                }
                let len = field.precision.unwrap_or(data.len()).min(data.len());
                field.pad(&mut out, "", &data[..len], false);
            }
            b'q' => quote(&mut out, value).map_err(|e| error(ctx, e))?,
            b'c' | b'd' | b'i' | b'x' | b'X' | b'u' | b'o' => {
                // The positive i64 boundary rounds to 2^63 in binary64.
                let n = value
                    .to_integer()
                    .filter(|_| !matches!(value, Value::Number(n) if n >= i64::MAX as f64))
                    .ok_or_else(|| error(ctx, "expected an integer"))?;
                if field.op == b'c' {
                    field.pad(&mut out, "", &[n as u8], false);
                } else {
                    field.integer(&mut out, n);
                }
            }
            b'f' | b'g' | b'G' | b'e' | b'E' | b'a' | b'A' => {
                field.float(
                    &mut out,
                    value
                        .to_number()
                        .ok_or_else(|| error(ctx, "expected number"))?,
                );
            }
            _ => return Err(error(ctx, "unsupported string.format conversion")),
        }
        if out.len() > LIMIT {
            return Err(error(ctx, TOO_LONG));
        }
    }
    if out.len() + pattern.len() > LIMIT {
        return Err(error(ctx, TOO_LONG));
    }
    out.extend_from_slice(pattern);
    exec.fuel().consume(out.len() as i32);
    stack.replace(ctx, ctx.intern(&out));
    Ok(CallbackReturn::Return)
}

struct Field<'a> {
    flags: &'a [u8],
    width: usize,
    precision: Option<usize>,
    op: u8,
}

impl<'a> Field<'a> {
    fn parse(input: &mut &'a [u8]) -> Parsed<Self> {
        fn digits(input: &mut &[u8]) -> Parsed<usize> {
            let mut n = 0;
            for i in 0..3 {
                let Some(&b) = input.first().filter(|b| b.is_ascii_digit()) else {
                    break;
                };
                if i == 2 {
                    return Err("format width or precision too long");
                }
                n = n * 10 + usize::from(b - b'0');
                *input = &input[1..];
            }
            Ok(n)
        }
        let n = input.iter().take_while(|c| b"-+ #0".contains(c)).count();
        if n > 5 {
            return Err("too many format flags");
        }
        let flags = &input[..n];
        *input = &input[n..];
        let width = digits(input)?;
        let precision = if let Some(rest) = input.strip_prefix(b".") {
            *input = rest;
            Some(digits(input)?)
        } else {
            None
        };
        let (&op, rest) = input.split_first().ok_or("incomplete format conversion")?;
        *input = rest;
        Ok(Self {
            flags,
            width,
            precision,
            op,
        })
    }

    fn modified(&self) -> bool {
        self.width != 0 || self.precision.is_some() || !self.flags.is_empty()
    }

    fn sign(&self, negative: bool) -> &'static str {
        if negative {
            "-"
        } else if self.flags.contains(&b'+') {
            "+"
        } else if self.flags.contains(&b' ') {
            " "
        } else {
            ""
        }
    }

    fn pad(&self, out: &mut Vec<u8>, prefix: &str, body: &[u8], zero: bool) {
        let padding = self.width.saturating_sub(prefix.len() + body.len());
        let left = self.flags.contains(&b'-');
        let zeros = zero && !left && self.flags.contains(&b'0');
        if !left && !zeros {
            out.resize(out.len() + padding, b' ');
        }
        out.extend_from_slice(prefix.as_bytes());
        if zeros {
            out.resize(out.len() + padding, b'0');
        }
        out.extend_from_slice(body);
        if left {
            out.resize(out.len() + padding, b' ');
        }
    }

    fn integer(&self, out: &mut Vec<u8>, n: i64) {
        let alt = self.flags.contains(&b'#');
        let (prefix, mut body) = match self.op {
            b'x' => (if alt && n != 0 { "0x" } else { "" }, format!("{n:x}")),
            b'X' => (if alt && n != 0 { "0X" } else { "" }, format!("{n:X}")),
            b'o' => ("", format!("{n:o}")),
            b'u' => ("", (n as u64).to_string()),
            _ => (self.sign(n < 0), n.unsigned_abs().to_string()),
        };
        if let Some(precision) = self.precision {
            if precision == 0 && n == 0 {
                body.clear();
            } else {
                body = format!("{body:0>precision$}");
            }
        }
        if self.op == b'o' && alt && !body.starts_with('0') {
            body.insert(0, '0');
        }
        self.pad(out, prefix, body.as_bytes(), self.precision.is_none());
    }

    fn float(&self, out: &mut Vec<u8>, n: f64) {
        let alt = self.flags.contains(&b'#');
        let mut prefix = self.sign(n.is_sign_negative()).to_owned();
        let mut body = if matches!(self.op, b'a' | b'A') && n.is_finite() {
            prefix.push_str(if self.op == b'A' { "0X" } else { "0x" });
            hex_float(n.abs(), self.precision, alt)
        } else {
            decimal(
                n.abs(),
                self.op.to_ascii_lowercase(),
                self.precision.unwrap_or(6),
                alt,
            )
        };
        if self.op.is_ascii_uppercase() {
            body.make_ascii_uppercase();
        }
        self.pad(out, &prefix, body.as_bytes(), n.is_finite());
    }
}

// For %g, choose the notation using the exponent *after* rounding to
// significant digits. For example, 999.9 at three digits becomes 1e+03.
fn decimal(n: f64, op: u8, precision: usize, alternate: bool) -> String {
    if n.is_nan() {
        return "nan".into();
    }
    if n.is_infinite() {
        return "inf".into();
    }
    let mut exponent = None;
    let mut result = if op == b'f' {
        format!("{n:.precision$}")
    } else {
        let places = if op == b'g' {
            precision.saturating_sub(1)
        } else {
            precision
        };
        let scientific = format!("{n:.places$e}");
        let (mantissa, exp) = scientific.split_once('e').unwrap();
        let exp: i32 = exp.parse().unwrap();
        if op == b'g' && (-4..=places as i32).contains(&exp) {
            let decimals = (places as i32 - exp) as usize;
            format!("{n:.decimals$}")
        } else {
            exponent = Some(exp);
            mantissa.to_owned()
        }
    };
    if alternate && !result.contains('.') {
        result.push('.');
    }
    if !alternate && op == b'g' && result.contains('.') {
        result.truncate(result.trim_end_matches('0').trim_end_matches('.').len());
    }
    if let Some(exp) = exponent {
        result.push_str(&format!("e{exp:+03}"));
    }
    result
}

// Binary64 has thirteen hexadecimal fractional digits. Round discarded
// bits to even when %a requests fewer. %q keeps every significant bit.
fn hex_float(n: f64, precision: Option<usize>, alternate: bool) -> String {
    const ONE: u64 = 1 << 52;
    let raw = n.to_bits();
    let e = (raw >> 52) as i32;
    let exp = if n == 0.0 { 0 } else { e.max(1) - 1023 };
    let mut sig = raw & (ONE - 1);
    if e != 0 {
        sig |= ONE;
    }
    if let Some(p) = precision
        && p < 13
    {
        let shift = (13 - p) * 4;
        sig += (1 << (shift - 1)) - 1 + ((sig >> shift) & 1);
    }
    let mut frac = format!("{:013x}", sig & (ONE - 1));
    if let Some(p) = precision {
        frac.truncate(p);
        frac.extend(std::iter::repeat_n('0', p.saturating_sub(13)));
    } else {
        frac.truncate(frac.trim_end_matches('0').len());
    }
    let dot = if frac.is_empty() && !alternate {
        ""
    } else {
        "."
    };
    format!("{:x}{dot}{frac}p{exp:+}", sig >> 52)
}

fn quote(out: &mut Vec<u8>, value: Value<'_>) -> Parsed<()> {
    match value {
        Value::String(s) => {
            let data = s.as_bytes();
            if out.len() + data.len() + 2 > LIMIT {
                return Err(TOO_LONG);
            }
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
                if out.len() >= LIMIT {
                    return Err(TOO_LONG);
                }
            }
            out.push(b'"');
        }
        Value::Integer(i64::MIN) => out.extend_from_slice(b"0x8000000000000000"),
        Value::Boolean(_) | Value::Nil | Value::Integer(_) => {
            out.extend_from_slice(value.to_string().as_bytes())
        }
        Value::Number(n) => {
            if n.is_sign_negative() {
                out.push(b'-');
            }
            if n.is_finite() {
                out.extend_from_slice(b"0x");
                out.extend_from_slice(hex_float(n.abs(), None, false).as_bytes());
            } else {
                out.extend_from_slice(if n.is_nan() { b"nan" } else { b"inf" });
            }
        }
        _ => return Err("value has no Lua literal form"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::run;

    #[test]
    fn flags_widths_and_integer_precision() {
        run(r##"
            local f = string.format
            assert(("%02x%02x%02x"):format(5,64,255)=="0540ff")
            assert(f("U+%04X %04X",97,128640)=="U+0061 1F680")
            assert(f("%#08x|%#X|%#o|%#.0o",31,31,9,0)=="0x00001f|0X1F|011|0")
            assert(f("%05d|%+5i|% d|%-04d",-42,37,2,9)=="-0042|  +37| 2|9   ")
            assert(f("%08.4d|%.0d|%d",12,0,"21")=="    0012||21")
            assert(f("%u/%X",-1,-2)=="18446744073709551615/FFFFFFFFFFFFFFFE")
            assert(f("%%[%3c]%c",300,0)=="%[  ,]\0")
        "##);
    }

    #[test]
    fn floating_formats_round_before_choosing_exponent() {
        run(r##"
            local f = string.format
            assert(f("%.3f|%+010.3f|%#.0f",1.2346,-2.5,1.1)=="1.235|-00002.500|1.")
            assert(f("%.2e|%.3E|%g",0.0000012,1200,0.25)=="1.20e-06|1.200E+03|0.25")
            assert(f("%.3g|%.4G|%#.4g",999.9,0.000012,1.25)=="1e+03|1.2E-05|1.250")
            assert(f("%g|%g|%g|%.0g",0.0001,0.00001,100,91)=="0.0001|1e-05|100|9e+01")
            assert(f("%.0f %.0f %.2a %A",2.5,3.5,1.5,-31)=="2 4 0x1.80p+0 -0X1.FP+4")
            assert(f("%s %s",1.0,1/3)=="1.0 0.33333333333333")
        "##);
    }

    #[test]
    fn format_keeps_byte_strings_quotes_and_metamethod_order() {
        run(r##"
            local f = string.format
            assert(f("%5.2s%-4s","abc","d")=="   abd   ")
            assert(f("%s", "x\0y")=="x\0y")
            assert(#f("%.2s", "주")==2 and f("%s",nil)=="nil")
            assert(f("%q%q%q%q",nil,false,-42,1.5)=="nilfalse-420x1.8p+0")
            assert(f("%q", "\0001\0a\\\"")=="\"\\0001\\0a\\\\\\\"\"")
            local n=0
            local o=setmetatable({},{__tostring=function()
                n=n+1
                return "v"..n
            end})
            assert(f("first %4s %02d then %-3s!",o,3,o,o)=="first   v1 03 then v2 !")
            assert(n==2)
            assert(not pcall(f,"%s",setmetatable({},{__tostring=function() error("bad") end})))
        "##);
    }

    #[test]
    fn format_rejects_bad_conversions_and_unbounded_output() {
        run(r##"
            local f = string.format
            assert(not pcall(f,"%d",1.25))
            assert(not pcall(f,"%d",2^63))
            assert(not pcall(f,"%d"))
            assert(not pcall(f,"%",1))
            assert(not pcall(f,"%p",1))
            assert(not pcall(f,"%q",{}))
            assert(not pcall(f,"%3s","a\0b"))
            assert(not pcall(f,"%100d",1))
            assert(not pcall(f,"%.100g",1))
            assert(not pcall(f,"%0000000d",1))
            local s=string.rep("x",1048576)
            assert(not pcall(f,"%s%s%s%s%s",s,s,s,s,s))
            assert(not pcall(f,"%.1s%.1s%.1s%.1s%.1s",s,s,s,s,s))
        "##);
    }
}
