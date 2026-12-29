//! Deterministic job time and byte-string digests for Lua packages.
//! No host clock, environment, file access or process APIs are exposed.
use crate::{
    eqtb::civil_date,
    md5::{hex, md5},
};
use piccolo::{Callback, CallbackReturn, Context, Error, Lua, Table, Value};

fn error<'gc>(ctx: Context<'gc>, message: &'static str) -> Error<'gc> {
    Error::from(Value::String(ctx.intern_static(message.as_bytes())))
}

pub(super) fn install(lua: &mut Lua) {
    lua.enter(|ctx| {
        let checksums = Table::new(&ctx);
        for name in ["sum", "sumhexa", "sumHEXA"] {
            let digest = Callback::from_fn(&ctx, move |ctx, mut exec, mut stack| {
                let Value::String(input) = stack.get(0) else {
                    return Err(error(ctx, "expected a byte string"));
                };
                if input.len() > 1024 * 1024 {
                    return Err(error(ctx, "Lua checksum input limit exceeded"));
                }
                exec.fuel().consume(input.len() as i32);
                let bytes = md5(input.as_bytes());
                let value = match name {
                    "sum" => ctx.intern(&bytes),
                    "sumhexa" => ctx.intern(hex(&bytes).to_ascii_lowercase().as_bytes()),
                    _ => ctx.intern(hex(&bytes).as_bytes()),
                };
                stack.replace(ctx, value);
                Ok(CallbackReturn::Return)
            });
            checksums.set(ctx, name, digest).expect("static key");
        }
        ctx.set_global("md5", checksums).expect("static key");

        let os = Table::new(&ctx);
        let system = if cfg!(windows) { "windows" } else { "unix" };
        os.set(ctx, "type", ctx.intern(system.as_bytes()))
            .expect("static key");
        let time = Callback::from_fn(&ctx, |ctx, _, mut stack| {
            if !stack.get(0).is_nil() {
                return Err(error(ctx, "os.time only accepts the job clock"));
            }
            stack.replace(ctx, ctx.get_global("_epoch"));
            Ok(CallbackReturn::Return)
        });
        os.set(ctx, "time", time).expect("static key");
        let date = Callback::from_fn(&ctx, |ctx, mut exec, mut stack| {
            let format = match stack.get(0) {
                Value::Nil => b"%c" as &[u8],
                Value::String(s) => s.as_bytes(),
                _ => return Err(error(ctx, "expected a date format")),
            };
            if format.len() > 4096 {
                return Err(error(ctx, "Lua date format limit exceeded"));
            }
            exec.fuel().consume(format.len() as i32);
            let seconds = match stack.get(1) {
                Value::Nil => ctx.get_global("_epoch"),
                value => value,
            }
            .to_integer()
            .ok_or_else(|| error(ctx, "expected integer epoch seconds"))?;
            stack.replace(ctx, date_value(ctx, format, seconds)?);
            Ok(CallbackReturn::Return)
        });
        os.set(ctx, "date", date).expect("static key");
        ctx.set_global("os", os).expect("static key");
    });
}

fn date_value<'gc>(
    ctx: Context<'gc>,
    mut pattern: &[u8],
    seconds: i64,
) -> Result<Value<'gc>, Error<'gc>> {
    // Support the four-digit year range, including dates before 1970.
    if !(-62_135_596_800..253_402_300_800).contains(&seconds) {
        return Err(error(ctx, "date outside years 1 to 9999"));
    }
    let days = seconds.div_euclid(86_400);
    let (year, month, day) = civil_date(days);
    let (hour, min, sec) = (
        seconds.div_euclid(3600).rem_euclid(24),
        seconds.div_euclid(60).rem_euclid(60),
        seconds.rem_euclid(60),
    );
    let wday = (days + 4).rem_euclid(7) as usize;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let m = month as usize - 1;
    let yday = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][m]
        + day
        + i32::from(leap && month > 2);
    let zone = if let Some(utc) = pattern.strip_prefix(b"!") {
        pattern = utc;
        "GMT"
    } else {
        "UTC"
    };
    if pattern == b"*t" {
        let fields = Table::new(&ctx);
        for (name, value) in [
            ("year", year),
            ("month", month),
            ("day", day),
            ("hour", hour as i32),
            ("min", min as i32),
            ("sec", sec as i32),
            ("wday", wday as i32 + 1),
            ("yday", yday),
        ] {
            fields.set(ctx, name, value)?;
        }
        fields.set(ctx, "isdst", false)?;
        return Ok(Value::Table(fields));
    }
    let weekday = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][wday];
    let mon = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][m];
    let mut out = Vec::new();
    let mut bytes = pattern.iter();
    while let Some(&b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let field = match bytes.next() {
            Some(b'%') => "%".into(),
            Some(b'z') => "+0000".into(),
            Some(b'Z') => zone.into(),
            Some(b'Y') => format!("{year:04}"),
            Some(b'y') => format!("{:02}", year % 100),
            Some(b'm') => format!("{month:02}"),
            Some(b'd') => format!("{day:02}"),
            Some(b'H') => format!("{hour:02}"),
            Some(b'M') => format!("{min:02}"),
            Some(b'S') => format!("{sec:02}"),
            Some(b'w') => wday.to_string(),
            Some(b'u') => ((wday + 6) % 7 + 1).to_string(),
            Some(b'j') => format!("{yday:03}"),
            Some(b'a') => weekday.into(),
            Some(b'b') => mon.into(),
            Some(b'F') => format!("{year:04}-{month:02}-{day:02}"),
            Some(b'x') => format!("{month:02}/{day:02}/{:02}", year % 100),
            Some(b'T' | b'X') => format!("{hour:02}:{min:02}:{sec:02}"),
            Some(b'c') => format!("{weekday} {mon} {day:2} {hour:02}:{min:02}:{sec:02} {year:04}"),
            _ => return Err(error(ctx, "unsupported date conversion")),
        };
        out.extend_from_slice(field.as_bytes());
    }
    Ok(Value::String(ctx.intern(&out)))
}

#[cfg(test)]
mod tests {
    use super::install;
    use piccolo::{Closure, Executor, Lua};

    fn run(text: &str) {
        let mut lua = Lua::core();
        install(&mut lua);
        let exec = lua.enter(|ctx| {
            ctx.set_global("_epoch", 1_000_000_000i64).unwrap();
            let f = Closure::load(ctx, Some("check"), text.as_bytes()).unwrap();
            ctx.stash(Executor::start(ctx, f.into(), ()))
        });
        lua.execute::<()>(&exec).unwrap();
    }
    #[test]
    fn byte_string_digests() {
        run(r#"
            assert(md5.sumhexa("abc")=="900150983cd24fb0d6963f7d28e17f72")
            assert(md5.sumHEXA("abc")=="900150983CD24FB0D6963F7D28E17F72")
            assert(md5.sumhexa("x\000z")=="4b7689dac9faf3b3effaa99c4218c77c")
            assert(#md5.sum("abc")==16)
            assert(not pcall(md5.sum,{}))
        "#);
    }

    #[test]
    fn dates_use_the_job_epoch_and_utc() {
        run(r#"
            assert(os.time()==1000000000 and os.date("%z")=="+0000")
            assert(os.date("%c")=="Sun Sep  9 01:46:40 2001")
            assert(os.date("!%F %T %j %w %u %Z")=="2001-09-09 01:46:40 252 0 7 GMT")
            assert(os.date("%Y-%m-%d %H:%M:%S %j %w %u %Z",-1)=="1969-12-31 23:59:59 365 3 3 UTC")
            assert(os.date("!%F %T %j %w %u %Z",951782400)=="2000-02-29 00:00:00 060 2 2 GMT")
            local t=os.date("!*t",0)
            assert(t.year==1970 and t.month==1 and t.day==1 and t.wday==5 and t.yday==1)
            assert(t.hour==0 and t.min==0 and t.sec==0 and t.isdst==false)
            assert(os.execute==nil and os.getenv==nil)
            assert(not pcall(os.date,"%Q"))
            assert(not pcall(os.date,"%Y",253402300800))
        "#);
    }
}
