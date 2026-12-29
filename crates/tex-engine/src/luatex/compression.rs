//! LuaTeX's one-shot zlib interface. The stream result is a byte string
//! and a numeric zlib status, including partial bytes on truncated input.
use flate2::read::{DeflateEncoder, GzDecoder, ZlibEncoder};
use flate2::{Compression, Crc, Decompress, FlushDecompress, GzBuilder, Status};
use piccolo::{Callback, CallbackReturn, Context, Error, Fuel, Lua, Stack, Table, Value};
use std::borrow::Cow;
use std::io::{ErrorKind, Read};

const LIMIT: usize = 4 * 1024 * 1024;
const STREAM_END: f64 = 1.0;
const NEED_DICT: f64 = 2.0;
const STREAM_ERROR: f64 = -2.0;
const DATA_ERROR: f64 = -3.0;
const BUF_ERROR: f64 = -5.0;

fn error<'gc>(ctx: Context<'gc>, message: &'static str) -> Error<'gc> {
    Error::from(Value::String(ctx.intern_static(message.as_bytes())))
}

fn data<'gc>(
    ctx: Context<'gc>,
    fuel: &mut Fuel,
    v: Value<'gc>,
) -> Result<Cow<'gc, [u8]>, Error<'gc>> {
    let input = match v {
        Value::String(s) => Cow::Borrowed(s.as_bytes()),
        Value::Integer(n) => Cow::Owned(n.to_string().into_bytes()),
        Value::Number(n) => Cow::Owned(format!("{n:?}").into_bytes()),
        _ => return Err(error(ctx, "expected a zlib byte string")),
    };
    if input.len() > LIMIT {
        return Err(error(ctx, "Lua zlib input limit exceeded"));
    }
    fuel.consume(input.len() as i32);
    Ok(input)
}

fn integer<'gc>(ctx: Context<'gc>, v: Value<'gc>) -> Result<i64, Error<'gc>> {
    v.to_integer()
        .ok_or_else(|| error(ctx, "expected a zlib integer"))
}

pub(super) fn install(lua: &mut Lua) {
    lua.enter(|ctx| {
        let zlib = Table::new(&ctx);
        for (name, encode) in [("compress", true), ("decompress", false)] {
            let f = Callback::from_fn(&ctx, move |ctx, mut exec, mut stack| {
                let input = data(ctx, exec.fuel(), stack.get(0))?;
                let result = if encode {
                    let options = settings(ctx, &stack, [-1, 8, 15, 8, 0])?;
                    compress(&input, options, exec.fuel())
                } else {
                    let [window] = settings(ctx, &stack, [15])?;
                    decompress(&input, window, exec.fuel())
                };
                match result {
                    Ok((out, code)) => stack.replace(ctx, (ctx.intern(&out), code)),
                    Err(Failure::Options) => stack.replace(ctx, (Value::Nil, STREAM_ERROR)),
                    Err(Failure::Limit) => {
                        return Err(error(ctx, "Lua zlib output limit exceeded"));
                    }
                }
                Ok(CallbackReturn::Return)
            });
            zlib.set(ctx, name, f).expect("static key");
        }
        let crc = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
            let sum = if stack.is_empty() {
                0
            } else {
                let seed = integer(ctx, stack.get(0))? as u32;
                let input = data(ctx, exec.fuel(), stack.get(1))?;
                crc32(seed, &input)
            };
            stack.replace(ctx, f64::from(sum));
            Ok(CallbackReturn::Return)
        });
        zlib.set(ctx, "crc32", crc).expect("static key");
        ctx.set_global("zlib", zlib).expect("static key");
        if let Value::Table(package) = ctx.get_global("package")
            && let Value::Table(loaded) = package.get(ctx, "loaded")
        {
            loaded.set(ctx, "zlib", zlib).expect("static key");
        }
    });
}

fn settings<'gc, const N: usize>(
    ctx: Context<'gc>,
    stack: &Stack<'gc, '_>,
    mut defaults: [i64; N],
) -> Result<[i64; N], Error<'gc>> {
    for (i, arg) in defaults.iter_mut().enumerate() {
        let value = stack.get(i + 1);
        if !value.is_nil() {
            *arg = integer(ctx, value)?;
        }
    }
    Ok(defaults)
}

#[derive(Debug)]
enum Failure {
    Options,
    Limit,
}

type Stream = Result<(Vec<u8>, f64), Failure>;

fn append(out: &mut Vec<u8>, buf: &[u8], fuel: &mut Fuel) -> Result<(), Failure> {
    fuel.consume(buf.len() as i32);
    if buf.len() > LIMIT - out.len() {
        return Err(Failure::Limit);
    }
    out.extend_from_slice(buf);
    Ok(())
}

fn read_stream(mut stream: impl Read, fuel: &mut Fuel) -> Stream {
    let mut out = Vec::new();
    let mut buf = [0; 8192];
    let code = loop {
        match stream.read(&mut buf) {
            Ok(0) => break STREAM_END,
            Ok(n) => append(&mut out, &buf[..n], fuel)?,
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => break BUF_ERROR,
            Err(_) => break DATA_ERROR,
        }
    };
    Ok((out, code))
}

fn compress(input: &[u8], options: [i64; 5], fuel: &mut Fuel) -> Stream {
    let [level, method, window, memory, strategy] = options;
    if !(-1..=9).contains(&level)
        || method != 8
        || !matches!(window, -15..=-9 | 8..=15 | 25..=31)
        || !(1..=9).contains(&memory)
        || !(0..=4).contains(&strategy)
    {
        return Err(Failure::Options);
    }
    let level = if level == -1 { 6 } else { level as u32 };
    let bits = (window.unsigned_abs() & 15).max(9);
    // The Rust backend uses a 32 KiB history. Stored blocks are valid at
    // narrower windows and never emit a forbidden distance reference.
    let compression = if (bits < 15 && input.len() > 1 << bits) || strategy >= 2 {
        Compression::none()
    } else {
        Compression::new(level)
    };
    match window {
        -15..=-9 => read_stream(DeflateEncoder::new(input, compression), fuel),
        25..=31 => read_stream(
            GzBuilder::new()
                .operating_system(3)
                .read(input, compression),
            fuel,
        ),
        _ => {
            let (mut out, code) = read_stream(ZlibEncoder::new(input, compression), fuel)?;
            // Advertise the selected window, including zlib's 8 to 9 bit
            // promotion, and recompute the RFC 1950 header check bits.
            if code == STREAM_END {
                let hint = match level {
                    0 | 1 => 0,
                    2..=5 => 1,
                    6 => 2,
                    _ => 3,
                };
                let mut header = ((bits as u16 - 8) << 12) | (8 << 8) | (hint << 6);
                header += 31 - header % 31;
                out[..2].copy_from_slice(&header.to_be_bytes());
            }
            Ok((out, code))
        }
    }
}

fn decompress(input: &[u8], window: i64, fuel: &mut Fuel) -> Stream {
    let gzip = match window {
        -15..=-8 | 0 | 8..=15 => false,
        16 | 24..=31 => true,
        32 | 40..=47 => input.starts_with(&[0x1f, 0x8b]),
        _ => return Err(Failure::Options),
    };
    if gzip {
        if input.len() >= 2 && !input.starts_with(&[0x1f, 0x8b]) {
            return Ok((Vec::new(), DATA_ERROR));
        }
        return read_stream(GzDecoder::new(input), fuel);
    }
    let wrapped = window >= 0;
    if wrapped && let [cmf, flg, ..] = *input {
        let bits = window & 15;
        if cmf & 15 != 8
            || u16::from_be_bytes([cmf, flg]) % 31 != 0
            || cmf > 0x78
            || (bits > 0 && i64::from(cmf >> 4) + 8 > bits)
        {
            return Ok((Vec::new(), DATA_ERROR));
        }
        if flg & 0x20 != 0 {
            return Ok((
                Vec::new(),
                if input.len() >= 6 {
                    NEED_DICT
                } else {
                    BUF_ERROR
                },
            ));
        }
    }

    // Read alone cannot distinguish a truncated deflate stream from EOF.
    // Track progress explicitly, including bytes written on the final call.
    let mut decoder = Decompress::new(wrapped);
    let mut out = Vec::new();
    let mut buf = [0; 8192];
    let code = loop {
        let before = decoder.total_in() as usize;
        let result = decoder.decompress(&input[before..], &mut buf, FlushDecompress::None);
        let n = decoder.total_out() as usize - out.len();
        append(&mut out, &buf[..n], fuel)?;
        match result {
            Ok(Status::StreamEnd) => break STREAM_END,
            Err(_) => break DATA_ERROR,
            Ok(_) if n == 0 && before == decoder.total_in() as usize => break BUF_ERROR,
            Ok(_) => {}
        }
    };
    Ok((out, code))
}

// flate2::Crc starts at zero. For a previous Lua checksum, resume the
// reflected CRC-32 update after undoing its final complement.
fn crc32(seed: u32, input: &[u8]) -> u32 {
    if seed == 0 {
        let mut crc = Crc::new();
        crc.update(input);
        return crc.sum();
    }
    let mut crc = !seed;
    for &byte in input {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 0 { 0 } else { 0xedb88320 };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use piccolo::{Closure, Executor};

    fn run(source: &str) {
        let mut lua = Lua::core();
        lua.enter(|ctx| {
            let package = Table::new(&ctx);
            package.set(ctx, "loaded", Table::new(&ctx)).unwrap();
            ctx.set_global("package", package).unwrap();
        });
        install(&mut lua);
        let exec = lua.enter(|ctx| {
            let f = Closure::load(ctx, Some("zlib"), source.as_bytes()).unwrap();
            ctx.stash(Executor::start(ctx, f.into(), ()))
        });
        lua.execute::<()>(&exec).unwrap();
    }

    #[test]
    fn byte_streams_and_native_luatex_fixture() {
        run(r#"
            local z = zlib
            assert(package.loaded.zlib == z)
            local input = "ab\0cd"
            local native = "\120\156\075\076\098\072\078\001\000\004\156\001\139"
            local text, code = z.decompress(native .. native)
            assert(text == input and code == 1)
            for _, level in ipairs({-1,0,1,6,9}) do
                local packed, status = z.compress(input, level)
                assert(status == 1 and math.type(status) == "float")
                local plain, result = z.decompress(packed)
                assert(plain == input and result == 1)
            end
            for _, bits in ipairs({-15,-9,9,15,25,31}) do
                local packed = z.compress(input, 6, 8, bits)
                local plain, result = z.decompress(packed, bits)
                assert(plain == input and result == 1)
                if bits > 0 then assert(z.decompress(packed,47) == input) end
            end
            local empty = z.compress("")
            assert(z.decompress(empty) == "")
            assert(z.decompress(native,0) == input)
        "#);
    }

    #[test]
    fn status_codes_and_bad_argument_types() {
        run(r#"
            local z = zlib
            local function check(bytes, expected, status)
                local text, code = z.decompress(bytes)
                assert(text == expected and code == status)
            end
            check("", "", -5)
            check("hello", "", -3)
            check("\120\032\000\000\000\000", "", 2)
            check("\120\156\075\076\098\072\078\001\000", "ab\0cd", -5)
            check("\120\156\075\076\098\072\078\001\000\004\156\001\000", "ab\0cd", -3)
            local bad, code = z.compress("x", 10)
            assert(bad == nil and code == -2)
            bad, code = z.decompress("abc", 7)
            assert(bad == nil and code == -2)
            assert(not pcall(z.compress, false) and not pcall(z.compress, "x", 1.5))
            assert(not pcall(z.decompress, "hello", {}))
        "#);
    }

    #[test]
    fn crc32_accepts_a_previous_checksum_and_binary_strings() {
        run(r#"
            local crc = zlib.crc32
            assert(crc() == 0 and crc(0, "123456789") == 3421780262)
            assert(crc(crc(0,"1234"),"56789") == 3421780262)
            assert(crc(-1, "abc\0") == 2045135027)
            assert(crc(0, 123) == 2286445522)
            assert(crc(1, "") == 1 and math.type(crc())=="float")
            assert(not pcall(crc, "abc") and not pcall(crc, 0))
        "#);
    }

    #[test]
    fn input_size_and_fuel_are_checked_before_decoding() {
        let mut lua = Lua::core();
        let mut fuel = Fuel::with(100);
        lua.enter(|ctx| {
            let bytes = Value::String(ctx.intern_static(b"abc"));
            assert_eq!(data(ctx, &mut fuel, bytes).unwrap().as_ref(), b"abc");
            assert_eq!(fuel.remaining(), 97);
            let large = Value::String(ctx.intern(&vec![0; LIMIT + 1]));
            assert!(data(ctx, &mut fuel, large).is_err());
        });
    }

    #[test]
    fn output_limit_applies_before_returning_a_partial_result() {
        let mut fuel = Fuel::with(i32::MAX);
        let source = vec![0; LIMIT + 1];
        let (packed, code) = compress(&source, [1, 8, 15, 8, 0], &mut fuel).unwrap();
        assert_eq!(code, STREAM_END);
        let before = fuel.remaining();
        assert!(matches!(
            decompress(&packed, 15, &mut fuel),
            Err(Failure::Limit)
        ));
        assert!(before - fuel.remaining() >= LIMIT as i32);
    }
}
