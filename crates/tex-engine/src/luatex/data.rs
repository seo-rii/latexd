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
        // Only compile-time target information is available to the job.
        os.set(ctx, "name", std::env::consts::OS)
            .expect("static key");
        os.set(ctx, "selfdir", ".").expect("static key");
        let uname = Callback::from_fn(&ctx, |ctx, _, mut stack| {
            let target = Table::new(&ctx);
            let sysname = match std::env::consts::OS {
                "linux" | "android" => "Linux",
                "windows" => "Windows",
                "macos" | "ios" => "Darwin",
                "freebsd" => "FreeBSD",
                "openbsd" => "OpenBSD",
                "netbsd" => "NetBSD",
                other => other,
            };
            target.set(ctx, "sysname", sysname)?;
            target.set(ctx, "machine", std::env::consts::ARCH)?;
            stack.replace(ctx, target);
            Ok(CallbackReturn::Return)
        });
        os.set(ctx, "uname", uname).expect("static key");
        let time = Callback::from_fn(&ctx, |ctx, _, mut stack| {
            let value = match stack.get(0) {
                Value::Nil => ctx.get_global("_epoch"),
                Value::Table(t) => Value::Integer(table_time(ctx, t)?),
                _ => return Err(error(ctx, "expected a date table")),
            };
            stack.replace(ctx, value);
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
            stack.replace(ctx, date_value(ctx, format, seconds, None)?);
            Ok(CallbackReturn::Return)
        });
        os.set(ctx, "date", date).expect("static key");
        ctx.set_global("os", os).expect("static key");
    });
}

fn table_time<'gc>(ctx: Context<'gc>, table: Table<'gc>) -> Result<i64, Error<'gc>> {
    let field = |name: &'static str, default: Option<i64>| {
        let invalid = |reason: &str| {
            Error::from(Value::String(
                ctx.intern(format!("field '{name}' {reason}").as_bytes()),
            ))
        };
        let value = match table.get(ctx, name) {
            Value::Nil => return default.ok_or_else(|| invalid("missing in date table")),
            Value::String(s) => s
                .to_str_lossy()
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(|n| Value::Number(n).to_integer()),
            value => value.to_integer(),
        }
        .ok_or_else(|| invalid("is not an integer"))?;
        // The Lua 5.3 field bounds also keep all the arithmetic below
        // within i64, even for large offsets that cancel one another.
        if !(-1_073_741_823..=1_073_741_823).contains(&value) {
            return Err(invalid("is out-of-bound"));
        }
        Ok(value)
    };
    let sec = field("sec", Some(0))?;
    let min = field("min", Some(0))?;
    let hour = field("hour", Some(12))?;
    let day = field("day", None)?;
    let month = field("month", None)? - 3;
    let year = field("year", None)? + month.div_euclid(12);
    let dst = !matches!(table.get(ctx, "isdst"), Value::Nil | Value::Boolean(false));

    // Invert civil_date, counting months from March so February ends
    // each leap year. Out-of-range days and times carry through midnight.
    let y = year.rem_euclid(400);
    let days = year.div_euclid(400) * 146_097 + y * 365 + y / 4 - y / 100
        + (153 * month.rem_euclid(12) + 2) / 5
        + day
        - 1
        - 719_468;
    let seconds = (days * 24 + hour - i64::from(dst)) * 3600 + min * 60 + sec;
    // LuaTeX also rejects the -1 failure sentinel of the time conversion.
    if seconds == -1 {
        return Err(error(ctx, "time result cannot be represented"));
    }
    // Validate the normalized date before mutating the caller's table.
    date_value(ctx, b"*t", seconds, Some(table))?;
    Ok(seconds)
}

fn date_value<'gc>(
    ctx: Context<'gc>,
    mut pattern: &[u8],
    seconds: i64,
    into: Option<Table<'gc>>,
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
        let fields = into.unwrap_or_else(|| Table::new(&ctx));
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

    #[test]
    fn time_normalizes_fields_in_place_in_utc() {
        run(r#"
            local t={year="1970", month=1, day=1, tag="unchanged"}
            assert(os.time(t)==43200 and t.year==1970 and t.hour==12 and t.min==0 and t.sec==0)
            assert(t.wday==5 and t.yday==1 and t.isdst==false and t.tag=="unchanged")
            t={year=1970, month=14, day=0, hour=-1, sec=61}
            assert(os.time(t)==34124461)
            assert(t.year==1971 and t.month==1 and t.day==30 and t.wday==7 and t.yday==30)
            assert(t.hour==23 and t.min==1 and t.sec==1)
            t={year=1970,month=1,day=1,hour=0,isdst=true}
            assert(os.time(t)==-3600 and t.isdst==false and t.year==1969 and t.hour==23)
            t={year=2000,month=3,day=1,hour=0,min=-1440}
            assert(os.time(t)==951782400 and t.month==2 and t.day==29 and t.yday==60)
            t={year=1900,month=2,day=29}
            os.time(t)
            assert(t.month==3 and t.day==1 and t.yday==60)
            assert(os.time(nil)==1000000000)
        "#);
    }

    #[test]
    fn time_round_trips_and_checks_range_before_changing_fields() {
        run(r#"
            for _,n in ipairs({-62135596800,-2208988800,-86401,-2,0,1,951782400,253402300799}) do
                assert(os.time(os.date("!*t",n))==n)
            end
            assert(not pcall(os.time,os.date("!*t",-1)))
            assert(not pcall(os.time,42) and not pcall(os.time,{}))
            for _,v in ipairs({true,{},1.25,"bad",1073741824,-1073741824,1e100}) do
                local t={year=1970,month=1,day=1,sec=v}
                assert(not pcall(os.time,t) and t.hour==nil and t.sec==v)
            end
            local overflow={year=9999,month=12,day=31,hour=24}
            assert(not pcall(os.time,overflow) and overflow.hour==24 and overflow.min==nil)
            assert(not pcall(os.time,{year=1,month=1,day=0}))
        "#);
    }

    #[test]
    fn platform_fields_expose_only_the_compile_target() {
        run(&format!(
            r#"
            assert(os.name=="{}" and os.selfdir==".")
            local t=os.uname()
            assert(type(t.sysname)=="string" and t.machine=="{}")
            for k in pairs(t) do assert(k=="machine" or k=="sysname") end
            t.machine="changed"
            assert(os.uname().machine~=t.machine)
        "#,
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
    }
}
